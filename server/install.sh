#!/bin/bash
# LoL Route relay: turns a fresh Ubuntu or Debian VPS into your own game relay.
#
#   sudo bash install.sh             set up (safe to run again: it prints the same key)
#   sudo bash install.sh 203.0.113.5 same, when you already know the public address
#   sudo bash install.sh remove      take everything off again
#
# It adds one WireGuard interface (gamerelay, only reachable from the server itself), one small
# service that removes duplicate packets (one public UDP port), and the firewall rules for those.
# Progress goes to stderr; the only thing on stdout is your key.
set -euo pipefail
umask 077

NAME=gamerelay
PORT=${PORT:-51841}       # public UDP port; open it in your provider's firewall too
WG_PORT=51840             # local only
NET=10.79.80
ETC=/etc/$NAME
OPT=/opt/$NAME
CONF=/etc/wireguard/$NAME.conf
UNIT=/etc/systemd/system/$NAME.service

say() { echo "[relay] $*" >&2; }
die() { echo "[relay] ERROR: $*" >&2; exit 1; }

remove() {
  systemctl disable --now "$NAME" "wg-quick@$NAME" >/dev/null 2>&1 || true
  rm -rf "$UNIT" "$CONF" "$ETC" "$OPT" "/etc/sysctl.d/99-$NAME.conf"
  systemctl daemon-reload
  say "removed. Your old key no longer works."
}

write_duplicator() {
  mkdir -p "$OPT"
  cat > "$OPT/duplicator.py" <<'PY'
#!/usr/bin/env python3
"""Packet duplicator, server side (the PC side is app/src/dup.rs).

The PC sends every small WireGuard packet three times, a few ms apart and over different source
ports. This drops the extra copies and hands the packet to the local WireGuard interface. Replies go
back the same way. A packet is only lost if ALL copies are lost.

Wire format: 8-byte token | 4-byte session id | 4-byte sequence number | WireGuard packet
A packet with session "PING" is a timing probe and is sent straight back.
The token only keeps strangers out of this program. The game traffic is protected by WireGuard.
"""
import collections, heapq, hmac, os, select, socket, struct, time

PORT = int(os.environ["RELAY_PORT"])
WG_PORT = int(os.environ["RELAY_WG_PORT"])
TOKEN = bytes.fromhex(os.environ["RELAY_TOKEN"])
COPIES = 3      # how many times each packet is sent (keep in step with dup.rs)
SMALL = 400     # only packets up to this size are repeated: game packets are small, downloads are not
DELAY = 0.005   # gap between copies, so one short burst of loss does not take them all
HDR = 16
WINDOW = 4096
RECENT = 2.0    # a port counts as in use for this long after the PC's latest packet

pub = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
pub.bind(("0.0.0.0", PORT))
wg = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
wg.connect(("127.0.0.1", WG_PORT))

addr = None                                 # where the PC currently is (learned from valid packets only)
addrs = {}                                  # every port it has used lately -> last time
session = None                              # the PC's session id; a new one means its counters restarted
seen, order = set(), collections.deque()
out_session, out_seq = os.urandom(4), 0
pending, tick = [], 0                       # extra copies waiting for their send time


def from_pc():
    global addr, addrs, session
    data, src = pub.recvfrom(2048)
    if len(data) <= HDR or not hmac.compare_digest(data[:8], TOKEN):
        return
    if data[8:12] == b"PING":
        pub.sendto(data, src)
        return
    now = time.monotonic()
    addrs[src] = now
    if len(addrs) > 8:
        addrs = {a: t for a, t in addrs.items() if now - t <= RECENT}
    if data[8:12] != session:
        session = data[8:12]
        seen.clear()
        order.clear()
    seq = data[12:16]
    if seq in seen:
        return
    addr = src                              # the copy that got here first came over the fastest path
    seen.add(seq)
    order.append(seq)
    if len(order) > WINDOW:
        seen.discard(order.popleft())
    wg.send(data[HDR:])


def from_wg():
    global out_seq, tick
    data = wg.recv(2048)
    if addr is None:
        return
    pkt = TOKEN + out_session + struct.pack(">I", out_seq & 0xFFFFFFFF) + data
    out_seq += 1
    pub.sendto(pkt, addr)
    if len(data) > SMALL:
        return
    newest = max(addrs.values())
    ways = [addr] + [a for a, t in addrs.items() if a != addr and newest - t <= RECENT]
    for extra in range(1, COPIES):
        tick += 1
        heapq.heappush(pending, (time.monotonic() + DELAY * extra, tick, pkt, ways[extra % len(ways)]))


while True:
    timeout = max(0.0, pending[0][0] - time.monotonic()) if pending else 1.0
    for sock in select.select([pub, wg], [], [], timeout)[0]:
        try:
            from_pc() if sock is pub else from_wg()
        except OSError:
            pass                            # e.g. WireGuard is restarting; keep going
    while pending and pending[0][0] <= time.monotonic():
        _, _, pkt, to = heapq.heappop(pending)
        try:
            pub.sendto(pkt, to)
        except OSError:
            pass
PY
  # the service runs as an unprivileged user, which must be able to read this
  chmod 755 "$OPT"
  chmod 644 "$OPT/duplicator.py"
}

public_ip() {
  local ip
  for url in https://api.ipify.org https://ipv4.icanhazip.com; do
    ip=$(curl -4 -fsS -m 8 "$url" 2>/dev/null | tr -d '[:space:]') || continue
    valid_ip "$ip" && { echo "$ip"; return; }
  done
  return 1
}

valid_ip() { [[ "$1" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]]; }

# Everything runs from a function, because bash may be reading this script from standard input.
main() {
  [ "$(id -u)" = 0 ] || die "run this as root (put sudo in front)"
  command -v systemctl >/dev/null || die "this needs a normal Linux server with systemd"
  if [ "${1:-}" = remove ]; then remove; return; fi
  [[ "$PORT" =~ ^[0-9]{2,5}$ ]] && [ "$PORT" -le 65535 ] || die "PORT has to be a number up to 65535"
  command -v apt-get >/dev/null || die "only Ubuntu and Debian are supported"

  if ! { command -v wg-quick && command -v python3 && command -v iptables && command -v curl; } >/dev/null; then
    say "installing WireGuard (about a minute)..."
    export DEBIAN_FRONTEND=noninteractive
    # a new server is often still updating itself: wait for that instead of failing
    apt-get -o DPkg::Lock::Timeout=180 update -qq </dev/null >/dev/null || die "apt-get update failed"
    apt-get -o DPkg::Lock::Timeout=180 install -y -qq wireguard-tools python3 iptables curl </dev/null >/dev/null || die "installing packages failed"
  fi

  local ip=${1:-} wan
  [ -n "$ip" ] || ip=$(public_ip) || die "could not find the public address. Run: sudo bash install.sh YOUR.SERVER.IP"
  valid_ip "$ip" || die "'$ip' is not an IPv4 address"
  wan=$(ip -4 route get 8.8.8.8 | grep -oP 'dev \K\S+') || die "no internet connection found"

  # Our own service may hold the port from an earlier run; anybody else is a problem.
  systemctl stop "$NAME" >/dev/null 2>&1 || true
  [ -z "$(ss -Hlun "sport = :$PORT")" ] || die "UDP port $PORT is used by another program. Choose one: PORT=51999 bash install.sh"

  say "creating your key..."
  mkdir -p "$ETC" /etc/wireguard
  for who in server client; do [ -s "$ETC/$who.key" ] || wg genkey > "$ETC/$who.key"; done
  [ -s "$ETC/token" ] || od -An -N8 -tx1 /dev/urandom | tr -d ' \n' > "$ETC/token"
  local token; token=$(cat "$ETC/token")
  printf 'RELAY_TOKEN=%s\nRELAY_PORT=%s\nRELAY_WG_PORT=%s\n' "$token" "$PORT" "$WG_PORT" > "$ETC/env"

  say "starting the relay..."
  printf 'net.ipv4.ip_forward=1\n' > "/etc/sysctl.d/99-$NAME.conf"
  sysctl -qw net.ipv4.ip_forward=1
  systemctl stop "wg-quick@$NAME" >/dev/null 2>&1 || true
  # Rules go to the top: some providers' images (Oracle) end their list with "reject everything".
  rule() {
    local t=$1 c=$2; shift 2
    echo "PostUp = iptables -w 10 -t $t -I $c 1 $*"
    echo "PostDown = iptables -w 10 -t $t -D $c $* || true"
  }
  {
    echo "[Interface]"
    echo "Address = $NET.1/24"
    echo "ListenPort = $WG_PORT"
    echo "MTU = 1400"
    echo "PrivateKey = $(cat "$ETC/server.key")"
    rule filter INPUT -i "$wan" -p udp --dport "$PORT" -j ACCEPT
    rule filter INPUT -i "$wan" -p udp --dport "$WG_PORT" -j DROP
    rule filter INPUT -i "$NAME" -j DROP
    rule filter FORWARD -i "$NAME" -o "$wan" -s "$NET.2/32" -j ACCEPT
    rule filter FORWARD -i "$wan" -o "$NAME" -d "$NET.2/32" -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
    rule nat POSTROUTING -s "$NET.2/32" -o "$wan" -j MASQUERADE
    echo
    echo "[Peer]"
    echo "PublicKey = $(wg pubkey < "$ETC/client.key")"
    echo "AllowedIPs = $NET.2/32"
  } > "$CONF"

  write_duplicator
  cat > "$UNIT" <<EOF
[Unit]
Description=LoL Route game relay (packet duplicator)
After=network-online.target wg-quick@$NAME.service
Wants=network-online.target

[Service]
EnvironmentFile=$ETC/env
ExecStart=/usr/bin/python3 $OPT/duplicator.py
DynamicUser=yes
Restart=always
RestartSec=2
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes

[Install]
WantedBy=multi-user.target
EOF
  chmod 644 "$UNIT"
  systemctl daemon-reload
  systemctl enable --now "wg-quick@$NAME" >/dev/null 2>&1 || die "WireGuard did not start. See: journalctl -u wg-quick@$NAME"
  systemctl enable --now "$NAME" >/dev/null 2>&1 || die "the relay did not start. See: journalctl -u $NAME"

  # Does it answer?
  RELAY_TOKEN=$token RELAY_PORT=$PORT python3 - <<'PY' || die "the relay does not answer. See: journalctl -u gamerelay"
import os, socket, sys
probe = bytes.fromhex(os.environ["RELAY_TOKEN"]) + b"PING" + bytes(12)
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(1)
for _ in range(10):
    try:
        s.sendto(probe, ("127.0.0.1", int(os.environ["RELAY_PORT"])))
        sys.exit(s.recv(64) != probe)
    except OSError:
        pass
sys.exit(1)
PY

  say "done. If your provider has its own firewall (Oracle, Google, AWS, Azure...), allow UDP port $PORT there."
  say "Your key is below. Treat it like a password."
  printf '{"Server":"%s","Port":%s,"LocalPort":51898,"Token":"%s","ServerPublicKey":"%s","Address":"%s.2","PrivateKey":"%s"}' \
    "$ip" "$PORT" "$token" "$(wg pubkey < "$ETC/server.key")" "$NET" "$(cat "$ETC/client.key")" | base64 -w0 | sed 's/^/RELAYKEY1:/'
  echo
}

main "$@"

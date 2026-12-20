#!/bin/bash
# Installs the relay on this machine, connects to it the way the app does, and removes it again.
# Meant for a throwaway machine (the GitHub test runs it). Needs root.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
key=$(bash server/install.sh 127.0.0.1)
[ "$key" = "$(bash server/install.sh 127.0.0.1)" ] || { echo "running it twice changed the key"; exit 1; }
json=$(base64 -d <<< "${key#RELAYKEY1:}")
field() { python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' "$json" "$1"; }

# A stand-in for the app: adds and removes the 16-byte header, sends every packet three times.
cat > "$tmp/app.py" <<'PY'
import os, select, socket, struct, sys
token, port = bytes.fromhex(sys.argv[1]), int(sys.argv[2])
wg = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); wg.bind(("127.0.0.1", 51898))
out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); out.connect(("127.0.0.1", port))
ses, n, peer, seen = os.urandom(4), 0, None, set()
while True:
    for s in select.select([wg, out], [], [])[0]:
        if s is wg:
            d, peer = wg.recvfrom(2048)
            for _ in range(3): out.send(token + ses + struct.pack(">I", n) + d)
            n += 1
        else:
            d = out.recv(2048)
            if d[8:16] not in seen and peer:
                seen.add(d[8:16]); wg.sendto(d[16:], peer)
PY
python3 "$tmp/app.py" "$(field Token)" "$(field Port)" &
trap 'kill %1 2>/dev/null || true; ip link del pc 2>/dev/null || true; ip netns del pc 2>/dev/null || true; rm -rf "$tmp"' EXIT

# The PC side of the tunnel lives in its own network namespace; its UDP socket stays outside.
ip netns add pc
ip link add pc type wireguard
(umask 077; field PrivateKey > "$tmp/pc.key")
wg set pc private-key "$tmp/pc.key" peer "$(field ServerPublicKey)" endpoint 127.0.0.1:51898 allowed-ips 0.0.0.0/0 persistent-keepalive 5
ip link set pc netns pc
ip -n pc addr add "$(field Address)/32" dev pc
ip -n pc link set pc mtu 1400 up
ip -n pc route add default dev pc
for _ in $(seq 15); do [ "$(wg show gamerelay latest-handshakes | awk '{print $2}')" != 0 ] && break; sleep 1; done
[ "$(wg show gamerelay latest-handshakes | awk '{print $2}')" != 0 ] || { echo "no WireGuard connection"; exit 1; }
ip netns exec pc curl -fsS -m 20 --resolve one.one.one.one:443:1.1.1.1 https://one.one.one.one/ -o /dev/null || { echo "nothing gets out through the relay"; exit 1; }

bash server/install.sh remove
! ip link show gamerelay 2>/dev/null && [ ! -e /etc/gamerelay ] || { echo "remove left something behind"; exit 1; }
! iptables-save | grep -E 'gamerelay|51841|10\.79\.80' || { echo "remove left firewall rules"; exit 1; }
echo "install: ok"
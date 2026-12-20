"""Tests the packet duplicator that is inside server/install.sh, against a stand-in for WireGuard.
Run:  python tests/test_duplicator.py      (any system, no admin rights, a few seconds)"""
import os, pathlib, re, socket, subprocess, sys, tempfile, time

script = (pathlib.Path(__file__).parent.parent / "server" / "install.sh").read_text(encoding="utf-8")
code = re.search(r"duplicator\.py\" <<'PY'\n(.*?)\nPY\n", script, re.S).group(1)
TOKEN = bytes(range(8))


def udp(timeout=0.3):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    s.settimeout(timeout)
    return s


def drain(s):
    got = []
    while True:
        try:
            got.append(s.recvfrom(2048))
        except OSError:
            return got


wg, spare = udp(), udp()
port = spare.getsockname()[1]
spare.close()
with tempfile.TemporaryDirectory() as d:
    file = pathlib.Path(d) / "duplicator.py"
    file.write_text(code, encoding="utf-8")
    env = {**os.environ, "RELAY_TOKEN": TOKEN.hex(), "RELAY_PORT": str(port), "RELAY_WG_PORT": str(wg.getsockname()[1])}
    proc = subprocess.Popen([sys.executable, str(file)], env=env)
    try:
        pcs, relay = [udp() for _ in range(3)], ("127.0.0.1", port)
        probe = TOKEN + b"PING" + bytes(12)
        for _ in range(50):
            time.sleep(0.1)
            pcs[0].sendto(probe, relay)
            if drain(pcs[0]):
                break
        else:
            raise SystemExit("the duplicator does not answer probes")

        pcs[0].sendto(b"x" * 8 + b"PING" + bytes(12), relay)
        pcs[0].sendto(b"junk", relay)
        assert not drain(pcs[0]) and not drain(wg), "strangers must be ignored"

        for n in range(5):
            for pc in pcs:  # the same packet over three ports
                pc.sendto(TOKEN + b"ses1" + n.to_bytes(4, "big") + b"game%d" % n, relay)
        got = drain(wg)
        assert [g[0] for g in got] == [b"game%d" % n for n in range(5)], got

        wg.sendto(b"reply", got[0][1])
        answers = [drain(pc) for pc in pcs]
        assert [len(a) for a in answers] == [1, 1, 1], "one copy of a small reply over each port"
        assert len({a[0][0] for a in answers}) == 1 and answers[0][0][0][16:] == b"reply"

        wg.sendto(b"L" * 1200, got[0][1])
        assert sum(len(drain(pc)) for pc in pcs) == 1, "large packets are sent once"

        pcs[1].sendto(TOKEN + b"ses2" + bytes(4) + b"again", relay)
        assert [g[0] for g in drain(wg)] == [b"again"], "a restarted app starts counting again"
        print("duplicator: ok")
    finally:
        proc.kill()
        proc.wait()

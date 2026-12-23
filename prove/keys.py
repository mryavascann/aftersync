"""Redis as it comes from Docker Hub, set to have every write on its disk before it says OK (`appendfsync always`). Eight clients on
another host set keys and write down each that was answered; the server and its disk go; how many of those keys are not there?

keys.py OUT [ROUNDS]
keys.py client HOST PORT OUT     one client's process, eight connections"""
import json, os, socket, sys, threading, time


class Redis:
    def __init__(self, host, port, timeout=20): self.s = socket.create_connection((host, int(port)), timeout); self.s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1); self.f = self.s.makefile("rb")

    def __call__(self, *words):
        self.s.sendall(b"*%d\r\n" % len(words) + b"".join(b"$%d\r\n%s\r\n" % (len(w), w) for w in (str(w).encode() for w in words))); return self.answer()

    def answer(self):
        line = self.f.readline()
        if not line.endswith(b"\r\n"): raise ConnectionError("it hung up")
        kind, rest = line[:1], line[1:-2]
        if kind == b"-": raise RuntimeError(rest.decode())
        if kind == b"*": return [self.answer() for _ in range(int(rest))]
        if kind == b"$": return None if rest == b"-1" else self.f.read(int(rest) + 2)[:-2].decode()
        return rest.decode()


def client(host, port, out):
    told, lock = open(out, "w", buffering=1), threading.Lock()

    def one(who):
        r, n = Redis(host, port), 0
        while True:
            n += 1; asked = time.monotonic()
            if r("SET", f"{who}:{n}", n) != "OK": raise RuntimeError("not OK")
            at = time.monotonic()
            with lock: told.write(f"{who}\t{n}\t{at:.6f}\t{at - asked:.6f}\n")
    threads = [threading.Thread(target=one, args=(w,)) for w in range(8)]
    for t in threads: t.start()
    for t in threads: t.join()


def count(host, port, out):
    """Which of the keys that were answered are there with their value."""
    rows = [(int(w), int(n), float(at), float(took)) for w, n, at, took in (l.split("\t") for l in open(out) if l.endswith("\n"))]
    r, gone = Redis(host, port), 0
    for i in range(0, len(rows), 500):
        part = rows[i:i + 500]; gone += sum(v != str(n) for v, (_, n, _, _) in zip(r("MGET", *[f"{w}:{n}" for w, n, _, _ in part]), part))
    waits = sorted(x[3] for x in rows); print(json.dumps(dict(told=len(rows), gone=gone, a_second=round(len(rows) / (rows[-1][2] - rows[0][2])), wait_ms=round(waits[len(waits) // 2] * 1e3, 2))))


if sys.argv[1] == "client": client(*sys.argv[2:5])
if sys.argv[1] == "count": count(*sys.argv[2:5])
if sys.argv[1] in ("client", "count"): sys.exit()

import subprocess

from logs import behind
from node import *
from vx import boot, end, ex, rec, vx

ROUNDS, HOST = int(sys.argv[2]) if len(sys.argv) > 2 else 3, os.environ["VIRTAX_API"]
OUTSIDE = ["ip", "netns", "exec", "clients", sys.executable, "prove/keys.py"]


def answers(limit=90):
    began, last = time.time(), None
    while time.time() - began < limit:
        last = subprocess.run([*OUTSIDE, "count", HOST, PORT, "/tmp/none.tsv"], capture_output=True, text=True)
        if last.returncode == 0: return
        time.sleep(.3)
    raise RuntimeError(f"no answer: {last.stderr[-300:]} " + host(f"timeout 5 vx machine logs {M} | tail -20"))


def one(on, k):
    ex(M, "redis-cli", "flushall"); answers(); time.sleep(1); ours, path = Ours(on), f"/tmp/keys-{int(on)}{k}.tsv"
    clients = subprocess.Popen([*OUTSIDE, "client", HOST, PORT, path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT); time.sleep(4 + k * .37)
    lately = {line.split("\t")[0] for line in open(path).readlines()[-200:]}
    if clients.poll() is not None or len(lately) != 8: raise RuntimeError(f"only {len(lately)} of 8 clients are answered")
    left, gates = behind(), ours.gates(); die("gone", ours); clients.kill(); come_back("gone", ours); answers()
    r = json.loads(must(" ".join([*OUTSIDE, "count", HOST, PORT, path]))) | dict(behind_kib=left)
    print(WITH if on else PLAIN, k, r, "\n ", gates, flush=True); roomy(); return r


good, found = True, {PLAIN: [], WITH: []}
try:
    with open("/tmp/none.tsv", "w") as f: f.write("0\t0\t0\t0\n0\t0\t1\t0\n")
    disk, net = boot("docker.io/library/redis:8-alpine", "keys"), vx("network", "create", "--name", "n-keys")["id"]
    M = vx("machine", "create", disk, "--name", "keys", "--net", f"eth0={net}", "--memory", "512M", "--wait", "--",
           "redis-server", "--appendonly", "yes", "--appendfsync", "always", "--save", "", "--protected-mode", "no")["id"]
    PORT = str(vx("port", "allocate", "ports", "tcp", "--to", f"{M}:eth0:6379")["port"]); answers(); ex(M, "sync"); one_disk(); time.sleep(8); pool(os.environ.get("FAR") or 0)
    print({k: ex(M, "redis-cli", "config", "get", k).split() for k in ("appendonly", "appendfsync", "dir")})
    for k, on in by_turns(ROUNDS):
        side = WITH if on else PLAIN; r = one(on, k); found[side].append(r)
        for what, name in dict(told="told", gone="told and gone", behind_kib="KiB the pool did not have when it died", a_second="keys a second", wait_ms="a client waits, ms").items():
            rec(f"redis, {side}: {name}", [x[what] for x in found[side]])
        if on: good &= r["gone"] == 0
except Exception as e: went_wrong(e)
end(good)

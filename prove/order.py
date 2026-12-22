"""A machine writes numbered records to a disk, one after the other. Its disk is copied while it writes, and the server dies a
moment later. Is what comes back the disk as it once was, or one with later writes and without earlier ones?

order.py OUT ROUND...: a ROUND is KIND[+aftersync]@MS, how long after the copy began the server dies; KIND as in cut.py."""
import os, re, subprocess, sys, time, traceback

from node import *
from vx import RES, boot, ex, rec, save, vx

OUT, ROUNDS, RECORDS = sys.argv[1], sys.argv[2:], 24000

subprocess.run(["gcc", "-O2", "-static", "-o", "/tmp/ordered", "prove/ordered.c"], check=True)
image, data, net = boot("docker.io/library/busybox:1.37"), vx("disk", "create", "3G", "--name", "data")["id"], vx("network", "create", "--name", "n")["id"]
vx("disk", "wait", data, js=False)
M = vx("machine", "create", image, "--name", "writer", "--memory", "512M", "--cpus", "2", "--net", f"eth0={net}", "--block", f"data={data}", "--wait", "--", "sleep", "1000000")["id"]
if os.environ.get("FAR"): time.sleep(8); print(host(f"bash prove/far.sh {os.environ['FAR']}"))


# The program is brought along with every command and kept off the machine's own disk, which dies with the server as well.
ORDERED = open("/tmp/ordered", "rb").read()
BRING = 'mkdir -p /run/o && mount -t tmpfs o /run/o && cat > /run/o/ordered && chmod +x /run/o/ordered && exec /run/o/ordered "$@"'


def ready(limit=90):
    began = time.time()
    while True:
        try: ex(M, "sh", "-c", "mkdir -p /run/o"); return round(time.time() - began, 1)
        except Exception as e:
            if time.time() - began > limit: raise RuntimeError(f"not ready: {e!r}"[-600:])
            time.sleep(.3)


ready(); DISK = ex(M, "sh", "-c", "for d in /sys/block/vd*; do [ $(cat $d/size) = 6291456 ] && echo /dev/${d##*/}; done").strip()
ex(M, "sync"); print("the disk is", DISK, ex(M, "sh", "-c", "grep -H . /sys/block/vd*/size").split())


def one(number, kind, on, ms):
    ours = Ours(on); before = set(os.listdir(LAYERS))
    writer = subprocess.Popen(["vx", "machine", "exec", M, "--no-terminal", "--input", "--", "sh", "-c", BRING, "sh", "write", DISK, str(number), str(RECORDS)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    writer.stdin.write(ORDERED); writer.stdin.close(); time.sleep(1.5)
    if writer.poll() is not None: raise RuntimeError("the writer ended: " + writer.stdout.read().decode()[-400:])
    copy = subprocess.Popen(["vx", "disk", "copy", data, "--name", f"c{number}"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    while not (new := set(os.listdir(LAYERS)) - before): time.sleep(.0005)
    time.sleep(ms / 1e3); gates = ours.status() if on and ms > 100 else ""
    die(kind, ours); writer.kill(); copy.kill(); mended = come_back(kind, ours); ready()
    missing, last, there = map(int, ex(M, "sh", "-c", BRING, "sh", "read", DISK, str(number), str(RECORDS), inp=ORDERED, timeout=100).split())
    r = dict(first_missing=missing, last_there=last, there=there, later_without_earlier=max(0, there - missing) if missing >= 0 else 0)
    print(kind, "aftersync" if on else "plain", ms, "ms", r, sorted(new), "\n ", gates, "\n ", mended, "\n ", (copy.stdout.read() or "")[:200].strip(), "\n ", storage_said("read back from|frozen", 6), flush=True); return r


try:
    for number, r in enumerate(ROUNDS, 1):
        kind, on, ms = re.fullmatch(r"(\w+)(\+aftersync)?@(\d+)", r).groups(); got = one(number, kind, bool(on), int(ms))
        rec(f"{kind}, {'with aftersync' if on else 'plain virtax'}, {ms} ms after the copy began", got)
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host(f"tail -n 40 /tmp/aftersync.log; {OURS} status; vx machine list; timeout 5 vx machine logs {M} | tail -60; journalctl -u virtax-storage -u virtax-worker -u virtax-control -n 60 --no-pager -o cat | grep -v INFO | cut -c1-400"))
print(host("tail -n 25 /tmp/aftersync.log")); save(OUT)
sys.exit("FAILED" in RES)

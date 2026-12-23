"""A machine writes numbered records to a disk and flushes each before the next. Its disk is copied while it writes, and the
server dies a moment later. Is what comes back the disk as it once was, or one with later writes and without earlier ones?

order.py OUT KIND@MSxN...: how the server dies, as in cut.py; how long after the first record in the disk's new layer; and how
many rounds of it count for each side, by turns. A round counts when it could have gone wrong: the new layer had records, and the
old one was not all in the pool. That is judged from the storage server's files, for both sides alike."""
import re, subprocess, sys, threading, time, traceback

from logs import LAYERS, behind, records
from node import *
from vx import boot, end, ex, rec, vx

ROUNDS, RECORDS = [re.fullmatch(r"(\w+)@(\d+)x(\d+)", r).groups() for r in sys.argv[2:]], 24000

subprocess.run(["gcc", "-O2", "-static", "-o", "/tmp/ordered", "prove/ordered.c"], check=True)
image, data, net = boot("docker.io/library/busybox:1.37"), vx("disk", "create", "3G", "--name", "data")["id"], vx("network", "create", "--name", "n")["id"]
vx("disk", "wait", data, js=False)
M = vx("machine", "create", image, "--name", "writer", "--memory", "512M", "--cpus", "2", "--net", f"eth0={net}", "--block", f"data={data}", "--wait", "--", "sleep", "1000000")["id"]
# The program is brought along with every command and kept off the machine's own disk, which dies with the server as well.
ORDERED = open("/tmp/ordered", "rb").read()
BRING = 'mkdir -p /run/o && mount -t tmpfs o /run/o && cat > /run/o/ordered && chmod +x /run/o/ordered && exec /run/o/ordered "$@"'


def ready(limit=40):
    began = time.time()
    while True:
        try: return ex(M, "sh", "-c", "mkdir -p /run/o")
        except Exception as e:
            if time.time() - began > limit: raise RuntimeError(f"not ready: {e!r}"[-600:])
            time.sleep(.3)


class Writer:
    def __init__(self, number):
        self.last, self.said = -1, ""
        self.p = subprocess.Popen(["vx", "machine", "exec", M, "--no-terminal", "--input", "--", "sh", "-c", BRING, "sh", "write", DISK, str(number), str(RECORDS)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.p.stdin.write(ORDERED); self.p.stdin.close(); threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        for line in self.p.stdout:
            if line.strip().isdigit(): self.last = int(line)
            else: self.said += line.decode()

    def goes_on(self):
        if self.p.poll() is not None or not 0 <= self.last < RECORDS - 1: raise RuntimeError(f"the writer does not write at {self.last}: {self.said[-400:]}")


def one(number, kind, on, ms):
    ours, before, writer = Ours(on), set(os.listdir(LAYERS)), Writer(number)
    time.sleep(1.5); writer.goes_on()
    copy = subprocess.Popen(["vx", "disk", "copy", data, "--name", f"c{number}"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    asked, new = time.monotonic(), []
    while not new:
        new = [n for n in set(os.listdir(LAYERS)) - before if records(f"{LAYERS}/{n}", number, RECORDS, only_first=True)]
        if time.monotonic() - asked > 20: raise RuntimeError("the disk has no new layer that is written")
    changed = time.monotonic() - asked; time.sleep(ms / 1e3); writer.goes_on()
    in_new, left, gates = records(f"{LAYERS}/{new[0]}", number, RECORDS), behind(), ours.status()
    die(kind, ours); confirmed = writer.last; writer.p.kill(); copy.kill(); mended = come_back(kind, ours); ready()
    *stretches, (missing, last, there) = [[int(n) for n in line.split()] for line in ex(M, "sh", "-c", BRING, "sh", "read", DISK, str(number), str(RECORDS), inp=ORDERED, timeout=100).splitlines()]
    r = dict(counts=0 <= missing < min(in_new), later_without_earlier=there - missing if missing >= 0 else 0, first_missing=missing, last_there=last, there=there, stretches=stretches[:60], confirmed=confirmed + 1,
             new_layer_from=min(in_new), new_layer_records=len(in_new), behind_kib=left, layer_changed_after_ms=round(changed * 1e3))
    print(number, kind, WITH if on else PLAIN, ms, "ms", {k: r[k] for k in ('counts', 'later_without_earlier', 'first_missing', 'confirmed', 'behind_kib')}, new, "\n ", gates, "\n ", mended, "\n ", storage_said("read back from|sealed", 6), flush=True)
    roomy(); vx("disk", "remove", (copy.stdout.read().split() or ["-"])[-1], check=False, js=False); return r


good, number = True, 1_000_000
try:
    ready(); DISK = ex(M, "sh", "-c", "for d in /sys/block/vd*; do [ $(cat $d/size) = 6291456 ] && echo /dev/${d##*/}; done").strip(); ex(M, "sync")
    one_disk(); time.sleep(8); pool(os.environ.get("FAR") or 0)
    for kind, ms, times in ROUNDS:
        found = {PLAIN: [], WITH: []}
        for on in (False, False, True) * int(times):
            side = WITH if on else PLAIN
            number += 1; r = one(number, kind, on, int(ms)); found[side].append(r); rec(f"{kind}, {side}, {ms} ms after the new layer began", found[side])
            if on: good &= r["later_without_earlier"] == 0
        for side, rs in found.items():
            if sum(r["counts"] for r in rs) < int(times): print(f"{kind}, {side}: only {sum(r['counts'] for r in rs)} of {len(rs)} rounds could have gone wrong", flush=True)
except Exception as e:
    print('IT HAPPENED WITH', side, 'IN ROUND', number - 1_000_000, flush=True); traceback.print_exc(); rec('FAILED', repr(e)[:900]); closely(M, ready)
print(host("tail -n 25 /tmp/aftersync.log")); end(good)

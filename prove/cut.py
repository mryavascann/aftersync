"""The server dies while eight clients add rows. How many rows had a client been told of that are not there afterwards?

cut.py OUT KINDxN...: every KIND is done N times with plain virtax and N times with aftersync, by turns. How the server dies:
  gone     with all it had of its machines' disks: only the pool is left, and what the control node knows
  power    what was not synced to its disk is lost
  copy     the same, right after a copy of the machine was taken
  quiet    the same, when nothing was being written any more and the pool had all
  alone    as gone, while aftersync's own program was dead already; with aftersync only
  stuck    as power, while the pool did not answer and the machine's disk was copied twice; the pool answers again afterwards
  off      as power, 4 s after aftersync was switched off: not more may be gone than with plain virtax
Run it on a server that has one virtax node and nothing else: node.sh makes one."""
import os, re, subprocess, sys, time

from logs import behind
from node import *
from pg import *
from vx import end, rec, vx

ROUNDS = [re.fullmatch(r"(\w+?)x(\d+)", r).groups() for r in sys.argv[2:]]
KEPT = dict(told="told", gone="told and gone", sound="the table and its index are whole", behind_kib="KiB the pool did not have when it died",
            back_ms="how far back the loss goes, ms", a_second="rows a second", wait_ms="a client waits, ms", back_s="until the database takes connections again, s")


def all_in_the_pool(limit=60):
    """Until the pool has all, and has had it for a second. A database goes on writing for itself now and then."""
    began = since = time.time()
    while time.time() - since < 1:
        if behind(): since = time.time()
        if time.time() - began > limit: raise RuntimeError(f"the pool still lacks {behind()} KiB")
        time.sleep(.02)


def one(kind, on, k):
    fresh(); reached(); ours, path = Ours(on), f"/tmp/{kind}{int(on)}{k}.tsv"
    clients = Load(path); time.sleep(3 + k * .37)
    if kind == "copy": vx("machine", "capture", M, "--name", f"p{int(on)}{k}")
    if kind == "alone": ours.kill(); time.sleep(1)
    clients.all_answered()
    if kind == "quiet": clients.stop(); all_in_the_pool()
    copies = []
    if kind == "stuck":
        subprocess.Popen(["bash", "prove/far.sh", "14000"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(1.5)
        for c in "ab": copies.append(subprocess.Popen(["vx", "disk", "copy", BOOT, "--name", f"{c}{int(on)}{k}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)); time.sleep(2.5)
        print("copies asked for:", [c.poll() for c in copies], storage_said("frozen|sealed|new layer"))
    if kind == "off":
        if on: ours.kill(); must(f"{OURS} off")
        time.sleep(4)
    left, gates, how = behind(), ours.gates() if kind != "quiet" else "", "gone" if kind in ("gone", "alone") else "power"
    die(how, ours); clients.stop(); [c.kill() for c in copies]
    if copies: pool(os.environ["FAR"])
    mended = come_back(how, ours); back = ready()
    r = after(path) | dict(back_s=back, sound=sound(), behind_kib=left)
    print(kind, WITH if on else PLAIN, k, r, "\n ", gates, "\n ", mended, "\n ", storage_said("read back from|not served|sealed"), flush=True)
    copies or roomy(); return r


good, found = True, {}
try:
    one_disk(); time.sleep(8); pool(os.environ.get("FAR") or 0)     # only now: what the image took to upload is over
    for kind, times in ROUNDS:
        for k, on in by_turns(int(times)):
            if kind == "alone" and not on: continue
            side = WITH if on else PLAIN; r = one(kind, on, k); found.setdefault((kind, side), []).append(r)
            for what, name in KEPT.items(): rec(f"{kind}, {side}: {name}", [x[what] for x in found[kind, side]])
            if on and kind != "off": good &= r["gone"] == 0 and r["sound"] == "yes"
except Exception as e: went_wrong(e)
print(host("tail -n 25 /tmp/aftersync.log")); end(good)

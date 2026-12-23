"""One death of the server with plain virtax and one with aftersync, written down moment by moment, for the video: when each row
was told, which of them are gone, and what the gate was holding.

film.py OUT KIND [SECONDS]: KIND as in cut.py"""
import json, re, sys, threading, time

from node import *
from pg import *
from vx import vx

OUT, KIND, LONG = sys.argv[1], sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else 6
FAR, takes = os.environ.get("FAR"), {}


def one(on):
    reached(); ours = Ours(on); path = f"/tmp/film-{int(on)}.tsv"; clients = load(path); began, seen, over = time.monotonic(), [], threading.Event()

    def look():
        while not over.is_set():
            at = time.monotonic()
            if m := re.search(r"^virtax-x\S+\s+(\d+)\s+\S+\s+(\d+)\s+\S+\s+\S+\s+\d+\s+(.*)$", ours.status(), re.M): seen.append([round(at - began, 3), int(m[1]), int(m[2]), sum(map(int, re.findall(r"\((\d+) KiB", m[3])))])
            time.sleep(.04)
    watcher = threading.Thread(target=look)
    if on: watcher.start()
    time.sleep(LONG); copied = None
    if KIND == "copy": copied = time.monotonic() - began; vx("machine", "capture", M, "--name", f"film{int(on)}")
    over.set(); died = time.monotonic() - began; die(KIND, ours); stop(clients)
    if on: watcher.join()
    back = time.monotonic(); mended = come_back(KIND, ours); ready(); there = rows(); r = after(path)
    takes["with aftersync" if on else "plain virtax"] = dict(kind=KIND, copied_s=copied, died_s=died, back_s=round(time.monotonic() - back, 1), told=r["told"], gone=r["gone"], sound=sound(), mended=mended, held=seen,
        rows=[[round(at - began, 4), who, n, int((who, n) in there), round(took * 1e3, 2)] for who, n, at, took in told(path)])
    print(on, {k: v for k, v in takes["with aftersync" if on else "plain virtax"].items() if k not in ("rows", "held")}, len(seen), flush=True); q("truncate t"); time.sleep(1.5)


if FAR: time.sleep(8); print(host(f"bash prove/far.sh {FAR}"))
for on in (False, True): one(on)
json.dump(takes, open(OUT, "w"))

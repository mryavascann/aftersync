"""One death of the server with plain virtax and one with aftersync, written down moment by moment, for the video: when each row
was told, which of them are gone, and what the gate was holding.

film.py OUT KIND [SECONDS]: KIND as in cut.py. With `alone` and `silent` aftersync's program is killed halfway."""
import json, re, subprocess, sys, threading, time

from logs import behind
from node import *
from pg import *
from vx import ABOUT, vx

OUT, KIND, LONG, takes = sys.argv[1], sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else 6, {}
FAR = os.environ.get("FAR") or 0


def one(on):
    fresh(); reached(); ours = Ours(on); path = f"/tmp/film-{int(on)}.tsv"; clients = Load(path); began, seen, over = time.monotonic(), [], threading.Event()

    def look():
        while not over.is_set():
            at, left = time.monotonic(), behind(); m = re.search(r"^virtax-x\S+\s+(\d+)\s+\S+\s+(\d+)\s", ours.status(), re.M) if on else None
            seen.append([round(at - began, 3), left, *(map(int, m.groups()) if m else ())]); time.sleep(.03)
    watcher = threading.Thread(target=look)
    watcher.start(); time.sleep(LONG / 2); killed = copied = silenced = None
    if KIND in ("alone", "silent") and on: killed = time.monotonic() - began; ours.kill()
    if KIND == "silent":
        time.sleep(LONG / 2 - 3); silenced = time.monotonic() - began
        subprocess.Popen(["bash", "prove/far.sh", "14000"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(3)
    else: time.sleep(LONG / 2)
    if KIND == "copy": copied = time.monotonic() - began; vx("machine", "capture", M, "--name", f"film{int(on)}")
    how = "gone" if KIND in ("gone", "alone", "silent") else "power"; over.set(); watcher.join(); died = time.monotonic() - began; die(how, ours); clients.stop()
    if silenced: pool(FAR)
    back = time.monotonic(); mended = come_back(how, ours); ready(); there = rows(); r = after(path)
    first = min(who for who, *_ in told(path)); takes[WITH if on else PLAIN] = dict(kind=KIND, copied_s=copied, killed_s=killed, silenced_s=silenced, died_s=died, back_s=round(time.monotonic() - back, 1), told=r["told"], gone=r["gone"], sound=sound(), mended=mended, held=seen,
        rows=[[round(at - began, 4), who - first, n, int((who, n) in there), round(took * 1e3, 2)] for who, n, at, took in told(path)])
    print(on, {k: v for k, v in takes[WITH if on else PLAIN].items() if k not in ("rows", "held")}, len(seen), flush=True)


one_disk(); time.sleep(8); pool(FAR)
for on in (False, True): one(on)
ABOUT.update(ended=True, good=takes[WITH]["gone"] == 0 and takes[WITH]["sound"] == "yes")
with open(OUT, "w") as f: json.dump(dict(about=ABOUT, **takes), f)

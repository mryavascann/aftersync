"""One death of the server with plain virtax and one with aftersync, written down moment by moment, for the video: when each row
was told, which of them are gone, and what the gate was holding.

film.py OUT KIND [SECONDS [SILENT]]: KIND as in cut.py; SILENT: for how many of the seconds the pool does not answer, 3 if not said.
With `alone` aftersync's program is killed halfway, and with `silent` 2.5 s before the pool falls silent. What is done to the server is said on the terminal
that SCREEN names, if it does. Each step is said when it begins, and the time of it is noted."""
import json, os, re, subprocess, sys, threading, time

from logs import LAYERS, behind
from node import *
from pg import *
from vx import ABOUT, vx

OUT, KIND, LONG, takes = sys.argv[1], sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else 6, {}
FAR, SILENT = os.environ.get("FAR") or 0, float(sys.argv[4]) if len(sys.argv) > 4 else 3
SCREEN = open(os.environ["SCREEN"], "w", buffering=1) if os.environ.get("SCREEN") else None
DIM, AMBER, RED, TEAL, BOLD, OFF = "\x1b[38;5;246m", "\x1b[38;5;214m", "\x1b[38;5;203m", "\x1b[38;5;80m", "\x1b[1m", "\x1b[0m"
marks, VIRTAX, AFTERSYNC = {}, ABOUT["virtax"], host(f"{OURS} --version").split()[-1]


def step(name, *lines):
    marks[name] = time.time()
    if SCREEN: print(*lines, sep="\n", file=SCREEN)


def one(on):
    fresh(); reached(); ours = Ours(on); path = f"/tmp/film-{int(on)}.tsv"; marks.clear()
    step("begins", "\x1b[H\x1b[2J" + BOLD + (f"with aftersync {AFTERSYNC}" if on else f"plain virtax {VIRTAX}") + OFF + DIM + ", an ordinary Postgres in a machine" + OFF, ""); clients = Load(path); began, seen, over = time.monotonic(), [], threading.Event()

    def look():
        while not over.is_set():
            at, left = time.monotonic(), behind(); m = re.search(r"^virtax-x\S+\s+(\d+)\s+\S+\s+(\d+)\s", ours.status(), re.M) if on else None
            seen.append([round(at - began, 3), left, *(map(int, m.groups()) if m else ())]); time.sleep(.03)
    watcher = threading.Thread(target=look)
    watcher.start(); time.sleep(LONG / 2 if KIND != "silent" else LONG - SILENT - 2.5); killed = copied = silenced = None
    if KIND in ("alone", "silent") and on: killed = time.monotonic() - began; step("killed", "kill -9 aftersync", DIM + "  its program is dead, its gate is in the kernel" + OFF); ours.kill()
    if KIND == "silent":
        time.sleep(2.5); silenced = time.monotonic() - began; step("silenced", AMBER + "far.sh 14000", DIM + "  the pool does not answer any more" + OFF)
        subprocess.Popen(["bash", "prove/far.sh", "14000"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(SILENT)
    else: time.sleep(LONG / 2)
    if KIND == "copy": copied = time.monotonic() - began; vx("machine", "capture", M, "--name", f"film{int(on)}")
    how = "gone" if KIND in ("gone", "alone", "silent") else "power"; over.set(); watcher.join(); died = time.monotonic() - began
    step("died", RED + "kill -9 " + " ".join(u.removesuffix(".service") for u in UNITS.split()) + " virtax-vmm", DIM + "  the server dies" + OFF); die(how, ours); clients.stop()
    if silenced: pool(FAR)
    if how == "gone": step("wiped", RED + f"rm -rf {LAYERS}/*", DIM + "  and its copy of the disk with it" + OFF)
    step("starts", "systemctl start " + " ".join(u.removesuffix(".service") for u in UNITS.split())); back = time.monotonic(); mended = come_back(how, ours); ready()
    step("back", DIM + f"  the database takes connections again after {time.monotonic() - back:.0f} s" + OFF, "select who, n from t", DIM + "  is every row there that a client was told of?" + OFF, ""); there = rows(); r = after(path)
    step("counted", f"{BOLD}{r['told']:>9,}{OFF} rows acknowledged", f"{BOLD}{RED if r['gone'] else TEAL}{r['gone']:>9,}{OFF} of them missing"); time.sleep(6)
    first = min(who for who, *_ in told(path)); takes[WITH if on else PLAIN] = dict(kind=KIND, copied_s=copied, killed_s=killed, silenced_s=silenced, died_s=died, back_s=round(marks["back"] - marks["starts"], 1), told=r["told"], gone=r["gone"], sound=sound(), marks=dict(marks), mended=mended, held=seen,
        rows=[[round(at - began, 4), who - first, n, int((who, n) in there), round(took * 1e3, 2)] for who, n, at, took in told(path)])
    print(on, {k: v for k, v in takes[WITH if on else PLAIN].items() if k not in ("rows", "held")}, len(seen), flush=True)


one_disk(); time.sleep(8); pool(FAR)
for on in (False, True): one(on)
ABOUT.update(ended=True, good=takes[WITH]["gone"] == 0 and takes[WITH]["sound"] == "yes")
with open(OUT, "w") as f: json.dump(dict(about=ABOUT, **takes), f)

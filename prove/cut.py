"""The server dies while eight clients add rows. How many rows had a client been told of that are not there afterwards?

cut.py OUT ROUND...: a ROUND is KIND[+aftersync]xN, and KIND is how the server dies:
  power    what was not synced to its disk is gone, as when the power goes
  quiet    the same, when nothing was being written and the pool had all
  gone     its disk is gone with it: only the pool is left
  copy     as power, right after a copy of the machine was taken
  service  only the storage server dies, and is started again
Run it on a server that has one virtax node and nothing else: node.sh makes one."""
import os, re, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT, ROUNDS = sys.argv[1], sys.argv[2:]
FAR = os.environ.get("FAR")


def one(kind, on, k):
    reached(); ours = Ours(on); path = f"/tmp/{kind}{int(on)}{k}.tsv"; clients = load(path); time.sleep(3 + k * .37)
    if kind == "service":
        up = lambda: ex(M, "cat", "/proc/sys/kernel/random/boot_id").strip(); was = up()
        host("systemctl kill -s KILL virtax-storage.service"); time.sleep(8); stop(clients); r = after(path) | dict(same_machine=up() == was); ours.kill()
        host(f"{OURS} off"); print(kind, on, k, r, flush=True); q("truncate t"); return r
    if kind == "copy": vx("machine", "capture", M, "--name", f"p{int(on)}{k}")
    if kind == "quiet": stop(clients); time.sleep(1.5)
    gates = ours.gates()
    die(kind, ours); stop(clients); mended = come_back(kind, ours)
    back = ready(); r = after(path) | dict(back_s=back, sound=sound())
    print(kind, "aftersync" if on else "plain", k, r, "\n ", gates, "\n ", mended, flush=True)
    print(" ", storage_said("read back from|not served|frozen|sealed"), flush=True)
    q("truncate t"); time.sleep(1.5); return r


if FAR: time.sleep(8); print(host(f"bash prove/far.sh {FAR}"))     # only now: what the image took to upload is over
try:
    for r in ROUNDS:
        kind, on, n = re.fullmatch(r"(\w+?)(\+aftersync)?x(\d+)", r).groups(); rs = [one(kind, bool(on), k) for k in range(int(n))]
        name = f"{kind}, {'with aftersync' if on else 'plain virtax'}: "
        rec(name + "told", [r["told"] for r in rs]); rec(name + "told and gone", [r["gone"] for r in rs]); rec(name + "the database is sound", [r.get("sound") for r in rs])
        rec(name + "how far back the loss goes, ms", [r["back_ms"] for r in rs]); rec(name + "rows a second, a client waits ms", [[r["a_second"], r["wait_ms"]] for r in rs])
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host(f"tail -n 40 /tmp/aftersync.log; {OURS} status; vx machine list; systemctl --no-pager --plain list-units 'virtax*'; journalctl -u virtax-storage -u virtax-worker -u virtax-control -p warning -n 40 --no-pager -o cat | cut -c1-400"))
print(host("tail -n 25 /tmp/aftersync.log")); save(OUT)
sys.exit("FAILED" in RES)

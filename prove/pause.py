"""How long nobody is answered around a moment at which something is done to one of two machines, with clients at both.

pause.py OUT [TIMES [restarts]]: copies of the first machine's disk are taken, with plain virtax and with aftersync, and with
aftersync its program is killed as well. With `restarts` the storage server is started again instead. Beside every such moment
stands one later, at which nothing is done."""
import statistics as st, subprocess, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT, TIMES, RESTARTS = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 12, "restarts" in sys.argv
WITHIN = 7 if RESTARTS else 1      # s in which what was done may still be felt


def gap(answers, at):
    """The longest that no client was answered, in ms, of what falls into the time after `at` in which it may be felt."""
    inside = [a for a in answers if at - .5 < a < at + WITHIN + .5]
    return max((b - max(a, at) for a, b in zip(inside, inside[1:]) if b > at and a < at + WITHIN), default=WITHIN + .5) * 1e3


def rounds(name, act):
    paths = [f"/tmp/pause-{len(RES)}-{i}.tsv" for i in (0, 1)]; clients = [load(paths[0]), load(paths[1], DOOR)]; time.sleep(3); moments = []
    for _ in range(TIMES): moments.append(time.monotonic()); act(); time.sleep(max(0, moments[-1] + 2 * WITHIN + 1 - time.monotonic()))
    for c in clients: stop(c)
    for who, path, m in zip(("the machine", "its neighbour"), paths, (M, NEIGHBOUR)):
        answers = sorted(x[2] for x in told(path)); done, idle = [gap(answers, t) for t in moments], [gap(answers, t + WITHIN + .5) for t in moments]
        rec(f"{name}, {who}", {what: dict(median=round(st.median(g)), worst=round(max(g)), all=[round(x) for x in sorted(g)]) for what, g in (("then", done), ("nothing done", idle))} | dict(gone=after(path, m)["gone"]))
        q("truncate t", m)


_, NEIGHBOUR = machine("neighbour"); DOOR = prepare(NEIGHBOUR)
try:
    reached(); reached(port=DOOR); copies = lambda: vx("disk", "copy", BOOT)
    if RESTARTS:
        def restart(): host("systemctl restart virtax-storage")
        for turn in (1, 2):
            rounds(f"the storage server started again, plain virtax, {turn}", restart)
            ours = Ours(True); time.sleep(2); rounds(f"the storage server started again, with aftersync, {turn}", restart); print(ours.status()); ours.reboot()
        save(OUT); sys.exit()
    rounds("a copy, plain virtax", copies)
    ours = Ours(True); time.sleep(2)
    rounds("a copy, with aftersync", copies)
    def again(): ours.kill(); ours.start()
    rounds("our program killed and started", again)
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); standing()
    for m in (M, NEIGHBOUR):
        for what in (["true"], ["dd", "if=/dev/vda", "of=/dev/null", "bs=1M", "count=24", "skip=40", "iflag=direct"], ["psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", "select pid, state, wait_event_type, wait_event, left(query, 60) from pg_stat_activity"], ["dmesg"]):
            try: print(m, what[:1], ex(m, *what, timeout=15, check=False)[-1500:])
            except subprocess.TimeoutExpired: print(m, what[:1], "hangs")
print(host(f"{OURS} status; tail -n 40 /tmp/aftersync.log")); save(OUT)
sys.exit("FAILED" in RES)

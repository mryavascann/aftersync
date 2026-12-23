"""How long nobody is answered around a moment at which something is done to one of two machines, with clients at both.

pause.py OUT [TIMES [restarts]]: copies of the first machine's disk are taken, with plain virtax and with aftersync, and with
aftersync its program is killed as well. With `restarts` the storage server is started again instead. Beside every such moment
stands one later, at which nothing is done."""
import statistics as st, sys, time

from node import *
from pg import *
from vx import RES, end, rec, vx

TIMES, RESTARTS = int(sys.argv[2]) if len(sys.argv) > 2 else 12, "restarts" in sys.argv
WITHIN = 7 if RESTARTS else 1      # s in which what was done may still be felt


def gap(answers, at):
    """The longest that no client was answered, in ms, of the silences that touch the time after `at` in which it may be felt.
    A silence counts whole, however long after that time it ends."""
    return max(b - max(a, at) for a, b in zip(answers, answers[1:]) if b > at and a < at + WITHIN) * 1e3


def rounds(name, act):
    fresh(); fresh(NEIGHBOUR); paths = [f"/tmp/pause-{len(RES)}-{i}.tsv" for i in (0, 1)]; clients = [Load(paths[0]), Load(paths[1], DOOR)]; time.sleep(3); moments, took = [], []
    for _ in range(TIMES):
        moments.append(time.monotonic()); act(); took.append((time.monotonic() - moments[-1]) * 1e3)
        time.sleep(max(0, moments[-1] + 2 * WITHIN + 1 - time.monotonic()))
    for c in clients: c.all_answered(); c.stop()
    rec(f"{name}, the command itself, ms", dict(median=round(st.median(took)), worst=round(max(took))))
    for who, path, m in zip(("the machine", "its neighbour"), paths, (M, NEIGHBOUR)):
        answers = sorted(x[2] for x in told(path)); done, idle = [gap(answers, t) for t in moments], [gap(answers, t + WITHIN + .5) for t in moments]
        rec(f"{name}, {who}", {what: dict(median=round(st.median(g)), worst=round(max(g)), all=[round(x) for x in sorted(g)]) for what, g in (("then", done), ("nothing done", idle))} | dict(gone=after(path, m)["gone"]))


_, NEIGHBOUR = machine("neighbour"); DOOR = prepare(NEIGHBOUR)
try:
    reached(); reached(port=DOOR); copies = lambda: vx("disk", "copy", BOOT)
    if RESTARTS:
        def restart(): host("systemctl restart virtax-storage")
        for turn in (1, 2):
            rounds(f"the storage server started again, plain virtax, {turn}", restart)
            ours = Ours(True); time.sleep(2); rounds(f"the storage server started again, with aftersync, {turn}", restart); print(ours.status()); ours.reboot()
    else:
        for k, on in by_turns(2):
            ours = Ours(on); time.sleep(2); rounds(f"a copy, {WITH if on else PLAIN}, {k + 1}", copies)
            def again(): ours.kill(); ours.start()
            if on and k == 1: rounds("our program killed and started", again)
            ours.reboot()
    roomy()
except Exception as e: went_wrong(e)
end()

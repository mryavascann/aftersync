"""Machines that come while there is a gate for others: copies of a running machine, with its open connections, and one that
sleeps and wakes. Does anything leave them before their own gate is there?

born.py OUT [TIMES]"""
import re, sys, time, traceback

from node import *
from pg import *
from vx import RES, rec, save, vx

OUT, TIMES = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 6


def left(tap_before):
    """How many frames had left each new tap when its gate was there."""
    lines = re.findall(r"^(virtax-x\w+): a gate is there; (\d*) frames had left", open("/tmp/aftersync.log").read(), re.M)
    return [int(n or 0) for _, n in lines[tap_before:]], len(lines)


try:
    reached(); ours = Ours(True); time.sleep(2); _, seen = left(0); path = "/tmp/born.tsv"; clients = load(path); time.sleep(2)
    dark = vx("network", "create", "--name", "dark")["id"]
    for i in range(TIMES):
        point = vx("machine", "capture", M, "--name", f"p{i}")["id"]; vx("point", "wait", point, js=False)
        disk = vx("disk", "copy", next(d["disk"] for d in vx("point", "get", point)["disks"] if d["name"] == "boot"))["id"]; vx("disk", "wait", disk, js=False)
        copy = vx("machine", "create", disk, "--point", point, "--net", f"eth0={dark}", "--name", f"f{i}", "--wait")["id"]
        time.sleep(1.5); vx("machine", "stop", copy, "--force", "--wait", js=False)
    stop(clients); found, seen = left(seen); rec("copies of a running machine: frames that had left before its gate", found)
    clients = load("/tmp/wake.tsv")
    for i in range(TIMES):
        vx("machine", "hibernate", M, "--wait"); vx("machine", "wake", M, "--wait"); time.sleep(1.5)
    stop(clients); found, _ = left(seen); rec("one machine asleep and awake: frames that had left before its gate", found)
    print(ours.status())
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); standing()
print(host("tail -n 60 /tmp/aftersync.log")); save(OUT)
sys.exit("FAILED" in RES)

"""Machines that come while there is a gate for others: copies of a running machine, with its open connections, and one that
sleeps and wakes. Does anything leave them before their own gate is there?

born.py OUT [TIMES]"""
import re, sys, time

from node import *
from pg import *
from vx import end, rec, vx

TIMES = int(sys.argv[2]) if len(sys.argv) > 2 else 6


def left(tap_before):
    """How many packets had left each new tap when its gate was there. Each of the machines that came must be among them."""
    lines = re.findall(r"^(virtax-x\w+): a gate is there; (\d+) packets had left", open("/tmp/aftersync.log").read(), re.M)
    return [int(n) for _, n in lines[tap_before:]], len(lines)


def told(what, found):
    rec(what, found)
    if len(found) != TIMES: raise RuntimeError(f"{len(found)} gates are spoken of, and {TIMES} machines came")


try:
    reached(); ours = Ours(True); time.sleep(2); _, seen = left(0); path = "/tmp/born.tsv"; clients = Load(path); time.sleep(2)
    dark = vx("network", "create", "--name", "dark")["id"]
    for i in range(TIMES):
        point = vx("machine", "capture", M, "--name", f"p{i}")["id"]; vx("point", "wait", point, js=False)
        disk = vx("disk", "copy", next(d["disk"] for d in vx("point", "get", point)["disks"] if d["name"] == "boot"))["id"]; vx("disk", "wait", disk, js=False)
        copy = vx("machine", "create", disk, "--point", point, "--net", f"eth0={dark}", "--name", f"f{i}", "--wait")["id"]
        time.sleep(1.5); vx("machine", "stop", copy, "--force", "--wait", js=False)
    clients.stop(); found, seen = left(seen); told("copies of a running machine: packets that had left before its gate", found)
    clients = Load("/tmp/wake.tsv")
    for i in range(TIMES):
        vx("machine", "hibernate", M, "--wait"); vx("machine", "wake", M, "--wait"); time.sleep(1.5)
    clients.stop(); found, _ = left(seen); told("one machine asleep and awake: packets that had left before its gate", found)
    print(ours.status())
except Exception as e: went_wrong(e)
print(host("tail -n 60 /tmp/aftersync.log")); end()

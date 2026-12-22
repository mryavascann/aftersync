"""aftersync as a server's owner has it: installed under load, its program killed, the storage server started again, the server
shut down in order, a second machine made from a running one, and all of it taken away again. The machine lives through it.

install.py OUT"""
import json, os, re, subprocess, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT = sys.argv[1]
OURS = "/usr/local/bin/aftersync"
HOME = "/var/lib/aftersync"


def up(): return ex(M, "cat", "/proc/sys/kernel/random/boot_id").strip()


def pause(path, since):
    """The longest that no client was answered, in ms, from `since` on."""
    at = [x[2] for x in told(path) if x[2] > since - 1]
    return round(max(b - a for a, b in zip(at, at[1:])) * 1e3) if len(at) > 1 else None


def step(name, act, settle=3):
    """One thing done to the server while clients add rows: none told may be gone, and how long nobody was answered."""
    path = f"/tmp/install-{len(RES)}.tsv"; clients = load(path); time.sleep(2); began = time.monotonic(); said = act(); took = time.monotonic() - began
    time.sleep(settle); going = clients.poll() is None; stop(clients); r = after(path)
    rec(name, dict(told=r["told"], gone=r["gone"], nobody_answered_ms=pause(path, began), took_s=round(took, 1), clients_went_on=going, same_machine=up() == FIRST))
    if said: print("   ", str(said).replace("\n", "\n    ")[:1500], flush=True)
    q("truncate t")


def set_aside(): return [os.path.join(at, name) for at, names, _ in os.walk(f"{HOME}/aside") for name in names if at != f"{HOME}/aside"]


def left():
    """Whatever of ours is still in the kernel or on the disk."""
    found = [l for l in host("ls -d /sys/fs/bpf/aftersync /var/lib/aftersync /usr/local/bin/aftersync /etc/systemd/system/*aftersync* 2>/dev/null").splitlines() if l]
    found += re.findall(r"\b(?:as|ab)\d+(?=@)", host("ip -br link"))
    return found + [l for l in host("tc qdisc show; bpftool prog list 2>/dev/null").splitlines() if "aftersync" in l]


def in_order():
    """Shuts the server down as systemd does, and comes up as after a boot."""
    vx("machine", "stop", M, "--wait")
    host(f"systemctl stop aftersync {UNITS}"); host("systemctl stop aftersync-mend"); noted = os.path.exists(f"{HOME}/closed")
    path = f"{HOME}/open.json"; state = json.load(open(path)); state["boot"] = "the boot before"; json.dump(state, open(path, "w")); host(f"{OURS} off")
    host(f"systemctl start {UNITS} aftersync"); vx("machine", "start", M, "--wait")
    return dict(noted=noted, said=host("journalctl -u aftersync-mend -n 3 --no-pager -o cat"))


try:
    reached(); FIRST = up()
    step("installed", lambda: host("./install.sh"))
    step("our program killed", lambda: host("systemctl kill -s KILL aftersync; sleep .5; systemctl is-active aftersync"))
    step("the storage server started again", lambda: host("systemctl restart virtax-storage; journalctl -u aftersync-mend -n 2 --no-pager -o cat"), settle=6)
    step("the storage server killed", lambda: host("systemctl kill -s KILL virtax-storage"), settle=6)
    rec("set aside by all this", set_aside())
    for _ in range(3): step("a copy taken", lambda: vx("disk", "copy", BOOT) and "", settle=1)
    path = "/tmp/order.tsv"; clients = load(path); time.sleep(2); stop(clients); time.sleep(.3)
    print("shut down in order:", in_order()); ready(); r = after(path); rec("shut down in order", dict(told=r["told"], gone=r["gone"], set_aside=set_aside())); q("truncate t"); reached(); FIRST = up()
    print(host("systemctl --no-pager --plain list-units 'aftersync*' 'virtax*'; journalctl -u aftersync -n 30 --no-pager -o cat"))
    step("taken away", lambda: host("./install.sh remove"))
    rec("left of it", left())
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host("systemctl --no-pager status aftersync aftersync-mend virtax-storage | tail -60; vx machine list; journalctl -u aftersync -u aftersync-mend -n 60 --no-pager -o cat"))
save(OUT)
sys.exit("FAILED" in RES or any(isinstance(v, dict) and v.get("gone") for v in RES.values()))

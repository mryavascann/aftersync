"""aftersync as a server's owner has it: installed under load, its program killed, the storage server started again, copies taken
of a machine's disk, the server shut down in order, and all of it taken away again. Two machines live through it: the one these
things are done to, and a neighbour.

install.py OUT"""
import json, os, re, subprocess, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT = sys.argv[1]
OURS = "/usr/local/bin/aftersync"
HOME = "/var/lib/aftersync"


def up(): return [ex(m, "cat", "/proc/sys/kernel/random/boot_id").strip() for m in (M, NEIGHBOUR)]


def pause(path, since):
    """The longest that no client was answered, in ms, from `since` on."""
    at = [x[2] for x in told(path) if x[2] > since - 1]
    return round(max(b - a for a, b in zip(at, at[1:])) * 1e3) if len(at) > 1 else None


def step(name, act, settle=3):
    """One thing done to the server while clients add rows: none told may be gone, and how long nobody was answered."""
    path = f"/tmp/install-{len(RES)}.tsv"; near = path + ".near"; clients = [load(path), load(near, DOOR)]; time.sleep(2)
    began = time.monotonic(); said = act(); took = time.monotonic() - began
    time.sleep(settle); going = [c.poll() is None for c in clients]; [stop(c) for c in clients]; r, n = after(path), after(near, NEIGHBOUR)
    rec(name, dict(told=r["told"], gone=r["gone"], nobody_answered_ms=pause(path, began), wait_ms=r["wait_ms"], neighbour=dict(told=n["told"], gone=n["gone"], nobody_answered_ms=pause(near, began), wait_ms=n["wait_ms"]),
        took_s=round(took, 1), clients_went_on=going, same_machines=up() == FIRST))
    if said: print("   ", str(said).replace("\n", "\n    ")[:1500], flush=True)
    q("truncate t"); q("truncate t", NEIGHBOUR)


def set_aside(): return [os.path.join(at, name) for at, names, _ in os.walk(f"{HOME}/aside") for name in names if at != f"{HOME}/aside"]


def left():
    """Whatever of ours is still in the kernel or on the disk."""
    found = [l for l in host("ls -d /sys/fs/bpf/aftersync /var/lib/aftersync /usr/local/bin/aftersync /etc/systemd/system/*aftersync* 2>/dev/null").splitlines() if l]
    found += re.findall(r"\b(?:as|ab)\d+(?=@)", host("ip -br link"))
    return found + [l for l in host("tc qdisc show; bpftool prog list 2>/dev/null").splitlines() if "aftersync" in l]


def in_order():
    """Shuts the server down as systemd does, and comes up as after a boot."""
    for m in (M, NEIGHBOUR): vx("machine", "stop", m, "--wait")
    must(f"systemctl stop aftersync {UNITS}"); must("systemctl stop aftersync-mend"); noted = os.path.exists(f"{HOME}/closed")
    path = f"{HOME}/open.json"; state = json.load(open(path)); state["boot"] = "the boot before"; json.dump(state, open(path, "w")); host(f"{OURS} off")
    must(f"systemctl start {UNITS} aftersync"); [vx("machine", "start", m, "--wait") for m in (M, NEIGHBOUR)]
    return dict(noted=noted, said=host("journalctl -u aftersync-mend -n 3 --no-pager -o cat"))


_, NEIGHBOUR = machine("neighbour"); DOOR = prepare(NEIGHBOUR)
try:
    reached(); reached(port=DOOR); FIRST = up()
    step("nothing done, plain virtax", lambda: "")
    for _ in range(2): step(f"a copy taken, plain virtax, {_ + 1}", lambda: vx("disk", "copy", BOOT) and "", settle=1)
    step("installed", lambda: must("./install.sh && systemctl is-active aftersync aftersync-mend"))
    step("our program killed", lambda: must("systemctl kill -s KILL aftersync && sleep 2 && systemctl is-active aftersync"))
    step("the storage server started again", lambda: must("systemctl restart virtax-storage && systemctl is-active aftersync && journalctl -u aftersync-mend -n 2 --no-pager -o cat"), settle=6)
    step("the storage server killed", lambda: must("systemctl kill -s KILL virtax-storage"), settle=6)
    rec("set aside by all this", set_aside())
    step("nothing done", lambda: "")
    for _ in range(3): step(f"a copy taken, {_ + 1}", lambda: vx("disk", "copy", BOOT) and "", settle=1)
    path = "/tmp/order.tsv"; clients = load(path); time.sleep(2); stop(clients); time.sleep(.3)
    print("shut down in order:", in_order()); ready(); ready(m=NEIGHBOUR); r = after(path); rec("shut down in order", dict(told=r["told"], gone=r["gone"], set_aside=set_aside())); q("truncate t"); reached(); reached(port=DOOR); FIRST = up()
    print(host("systemctl --no-pager --plain list-units 'aftersync*' 'virtax*'; journalctl -u aftersync -n 30 --no-pager -o cat"))
    step("taken away", lambda: must("./install.sh remove"))
    rec("left of it", left())
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host("systemctl --no-pager status aftersync aftersync-mend virtax-storage | tail -60; vx machine list; journalctl -u aftersync -u aftersync-mend -n 60 --no-pager -o cat"))
save(OUT)
sys.exit("FAILED" in RES or any(isinstance(v, dict) and (v.get("gone") or v.get("neighbour", {}).get("gone")) for v in RES.values()))

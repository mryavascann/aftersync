"""aftersync as a server's owner has it: installed under load, its program killed, the storage server started again, copies taken
of a machine's disk, the server shut down in order, the storage server's directory lost, and all of it taken away again. Two machines live through it: the one these
things are done to, and a neighbour.

install.py OUT"""
import os, re, time

import node
from node import *
from pg import *
from vx import RES, end, ex, rec, vx

node.OURS = OURS = "/usr/local/bin/aftersync"
STORE = "/var/lib/virtax/storage"
ASIDE = f"{STORE}/aftersync-aside"
good = True


def up(): return [ex(m, "cat", "/proc/sys/kernel/random/boot_id").strip() for m in (M, NEIGHBOUR)]


def pause(path, since):
    """The longest that no client was answered, in ms, from `since` on."""
    at = [x[2] for x in told(path) if x[2] > since - 1]
    return round(max(b - a for a, b in zip(at, at[1:])) * 1e3) if len(at) > 1 else None


def step(name, act, settle=3):
    """One thing done to the server while clients add rows: none told may be gone, and how long nobody was answered."""
    global good
    fresh(); fresh(NEIGHBOUR); path = f"/tmp/install-{len(RES)}.tsv"; near = path + ".near"; clients = [Load(path), Load(near, DOOR)]; time.sleep(2)
    began = time.monotonic(); said = act(); took = time.monotonic() - began; time.sleep(settle)
    for c in clients: c.all_answered()     # all sixteen, each on the connection it began with
    broken = [c.stop() for c in clients]; r, n = after(path), after(near, NEIGHBOUR); same = up() == FIRST
    rec(name, dict(told=r["told"], gone=r["gone"], nobody_answered_ms=pause(path, began), wait_ms=r["wait_ms"], neighbour=dict(told=n["told"], gone=n["gone"], nobody_answered_ms=pause(near, began), wait_ms=n["wait_ms"]),
        took_s=round(took, 1), connections_that_broke=len("\n".join(broken).split("\n")) if any(broken) else 0, same_machines=same))
    good &= not r["gone"] and not n["gone"] and not any(broken) and same
    if said: print("   ", str(said).replace("\n", "\n    ")[:1500], flush=True)


def set_aside(): return host(f"ls -d {ASIDE}/*/*").splitlines() if os.path.isdir(ASIDE) else []


def left():
    """Whatever of ours is still in the kernel or on the disk."""
    found = [l for l in host(f"ls -d {ASIDE} /sys/fs/bpf/aftersync /var/lib/aftersync /usr/local/bin/aftersync /etc/systemd/system/*aftersync* 2>/dev/null").splitlines() if l]
    found += re.findall(r"\b(?:as|ab)\d+(?=@)", host("ip -br link"))
    found += [f"still running: {p}" for p in host("pgrep -x aftersync").split()]
    return found + [l for l in host("tc qdisc show; bpftool prog list 2>/dev/null").splitlines() if "aftersync" in l]


def refused():
    """The storage server requires the unit that mends: whoever stops that one by hand would stop every machine's disk."""
    said = host("systemctl stop aftersync-mend"); must("systemctl is-active virtax-storage aftersync-mend")
    if "refused" not in said: raise RuntimeError(f"the unit that mends let itself be stopped: {said}")
    return said


def in_order():
    """Shuts the server down as systemd does, and comes up as after a boot."""
    by_hand()
    for m in (M, NEIGHBOUR): vx("machine", "stop", m, "--wait")
    must(f"systemctl stop aftersync {UNITS}"); must("systemctl stop aftersync-mend"); noted = os.path.exists(f"{HOME}/closed")
    other_boot(); forget()
    must(f"systemctl start {UNITS} aftersync"); [vx("machine", "start", m, "--wait") for m in (M, NEIGHBOUR)]
    said = host("journalctl -u aftersync-mend -n 3 --no-pager -o cat")
    if not noted or "shut down in order" not in said: raise RuntimeError(f"it takes a shutdown for a death: {noted}, {said}")
    return said


def emptied():
    """The server dies and the storage server's directory is gone with it, itself and not only what was in it. Then what the README has its owner type, as it stands there."""
    kill_all(); host(f"systemctl kill -s KILL aftersync; systemctl stop aftersync aftersync-mend; rm -f {HOME}/closed; rm -rf {STORE}"); other_boot(); forget()
    host(f"systemctl start {UNITS} aftersync"); time.sleep(8)
    said = host("journalctl -u aftersync-mend -n 40 --no-pager -o cat | grep -m1 'Is its disk mounted'; systemctl is-active virtax-storage aftersync-mend"); rec("the storage server's directory lost: what is said", said[-900:])
    if "mounted" not in said or "\nactive" in said: raise RuntimeError(f"the storage server started on a directory that is not there, or nobody says why it did not: {said}")
    if "the-storage-servers-directory-is-gone" not in said: raise RuntimeError(f"it does not say where to read on: {said}")
    shown = host("aftersync status"); rec("the storage server's directory lost: what `status` says", shown[-900:])
    if "aftersync-mend" not in shown or shown.startswith("off"): raise RuntimeError(f"`status` does not say why no gate stands: {shown}")
    if os.path.exists(f"{HOME}/loose"): raise RuntimeError("it is noted that machines spoke without a gate, and every one had its own")
    with open("README.md", encoding="utf-8") as f: typed = re.search(r"### When the storage server's directory is gone\n.*?```bash\n(.*?)```", f.read(), re.S)[1]
    must(typed); began = time.time()
    while host("systemctl is-active aftersync").strip() != "active":
        if time.time() - began > 60: raise RuntimeError("aftersync did not come back by itself")
        time.sleep(.2)
    return typed


_, NEIGHBOUR = machine("neighbour"); DOOR = prepare(NEIGHBOUR)
try:
    reached(); reached(port=DOOR); FIRST = up()
    step("nothing done, plain virtax", lambda: "")
    for _ in range(2): step(f"a copy taken, plain virtax, {_ + 1}", lambda: vx("disk", "copy", BOOT) and "", settle=1)
    step("installed", lambda: must("./install.sh && systemctl is-active aftersync aftersync-mend"))
    step("our program killed", lambda: must("systemctl kill -s KILL aftersync && sleep 2 && systemctl is-active aftersync"))
    step("the storage server started again", lambda: must("systemctl restart virtax-storage && systemctl is-active aftersync && journalctl -u aftersync-mend -n 2 --no-pager -o cat"), settle=6)
    step("the storage server killed", lambda: must("systemctl kill -s KILL virtax-storage"), settle=6)
    step("the unit that mends asked to stop", refused)
    rec("set aside by all this", set_aside())
    step("nothing done", lambda: "")
    for _ in range(3): step(f"a copy taken, {_ + 1}", lambda: vx("disk", "copy", BOOT) and "", settle=1)
    fresh(); path = "/tmp/order.tsv"; clients = Load(path); time.sleep(2); clients.stop(); time.sleep(.3)
    print("shut down in order:", in_order()); ready(); ready(m=NEIGHBOUR); r = after(path); rec("shut down in order", dict(told=r["told"], gone=r["gone"], set_aside=set_aside()))
    good &= not r["gone"] and not set_aside(); reached(); reached(port=DOOR); FIRST = up()
    fresh(); fresh(NEIGHBOUR); path = "/tmp/emptied.tsv"; clients = [Load(path), Load(path + ".near", DOOR)]; time.sleep(3)
    for c in clients: c.all_answered()
    print("typed:", emptied()); [c.stop() for c in clients]; ready(); ready(m=NEIGHBOUR); r, n = after(path), after(path + ".near", NEIGHBOUR)
    rec("the storage server's directory lost", dict(told=r["told"], gone=r["gone"], neighbour=dict(told=n["told"], gone=n["gone"])))
    good &= not r["gone"] and not n["gone"]; reached(); reached(port=DOOR); FIRST = up()
    print(host("systemctl --no-pager --plain list-units 'aftersync*' 'virtax*'; journalctl -u aftersync -n 30 --no-pager -o cat"))
    step("taken away", lambda: must("./install.sh remove"))
    rec("left of it", left()); good &= not left()
except Exception as e:
    went_wrong(e); print(host("systemctl --no-pager status aftersync aftersync-mend virtax-storage | tail -60; journalctl -u aftersync -u aftersync-mend -n 60 --no-pager -o cat"))
end(good)

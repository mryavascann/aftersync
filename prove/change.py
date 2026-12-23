"""aftersync, installed as a server's owner has it, while virtax itself is changed to a newer release; a machine whose database
writes to two disks, through deaths of the server; one with a disk that nobody writes to; and a server that dies while its pool
does not answer.

change.py OUT NEWER"""
import json, os, re, sys, time

import node
from logs import LAYERS, behind
from node import *
from pg import *
from vx import ABOUT, end, ex, rec, vx

NEWER, WHO = sys.argv[2], os.environ["SUDO_USER"]
FAR = os.environ.get("FAR") or "0"
node.OURS = OURS = "/usr/local/bin/aftersync"
MINE = "aftersync aftersync-mend"


def said(lines=6): return host(f"journalctl -u aftersync -n {lines} --no-pager -o cat")


def release(): return re.search(r"\d+\.\d+\.\d+", must(f"grep -m1 ^version /home/{WHO}/one/cluster.toml"))[0]


def newer():
    """As docs.virtax.dev says: another version in cluster.toml, and `virtax-install up` again."""
    vx("machine", "stop", M, "--wait"); must(f"sed -i 's/^version = .*/version = \"{NEWER}\"/' ~{WHO}/one/cluster.toml")
    out = must(f"su - {WHO} -c 'cd one && ./virtax-install up cluster.toml'", timeout=400); vx("machine", "start", M, "--wait")
    return out[-700:]


def dies():
    """The server goes with all it had of its machines' disks, and boots again as an installed one does."""
    kill_all(); host(f"systemctl kill -s KILL aftersync; systemctl stop {MINE}; rm -f {HOME}/closed"); host(f"rm -rf {LAYERS}/*"); other_boot()
    if os.path.exists(OURS): forget()


def round_(on, k, meanwhile=lambda: None):
    must("./install.sh" if on else "./install.sh remove"); fresh(space="far" if SECOND else ""); reached()
    path = f"/tmp/two-{int(on)}{k}.tsv"; clients = Load(path); time.sleep(4 + k * .4); clients.all_answered(); meanwhile()
    left, gates = behind(), host(f"{OURS} status") if on else ""; dies(); clients.stop()
    pool(FAR); must(f"systemctl start {UNITS}" + (" aftersync" if on else "")); ready()
    r = after(path) | dict(sound=sound(), behind_kib=left); print(WITH if on else PLAIN, r, "\n", gates, flush=True); roomy(); return r


def rounds(name, times, meanwhile=lambda: None):
    global good
    found = {PLAIN: [], WITH: []}
    for k, on in by_turns(times):
        r = round_(on, k, meanwhile); found[WITH if on else PLAIN].append(r)
        if on: good &= r["gone"] == 0 and r["sound"] == "yes"
    for side, rs in found.items(): rec(f"{name}, {side}", {what: [r[what] for r in rs] for what in ("told", "gone", "sound", "behind_kib")})


good, SECOND = True, False
by_hand()
try:
    rec("at first", dict(release=release(), installed=must("./install.sh").splitlines()[-1], fits=must(f"{OURS} check")))
    reached(); path = "/tmp/before.tsv"; clients = Load(path); time.sleep(3); clients.all_answered(); clients.stop(); print(newer()); ready(); r = after(path)
    ABOUT["virtax"] = release()     # what all the rest is measured with
    rec("virtax changed under it", dict(release=release(), fits=must(f"{OURS} check"), told=r["told"], gone=r["gone"], ours=host(f"systemctl is-active {MINE}").split()))
    good &= r["gone"] == 0; print(host(f"{OURS} status"), said()); pool(FAR)

    disk = vx("disk", "create", "2G", "--name", "second")["id"]; vx("disk", "wait", disk, js=False); vx("machine", "plug", M, "block", "second", disk, "--mount", "/second")
    ex(M, "sh", "-c", "for i in $(seq 50); do mountpoint -q /second && break; sleep .2; done; mkdir -p /second/t && chown postgres /second/t")
    q("create tablespace far location '/second/t'"); q("alter system set checkpoint_timeout = '30s'"); q("select pg_reload_conf()"); ex(M, "sync"); SECOND = True
    rounds("a database on two disks", 3)

    # What it says when the pool does not answer; and the server dies in the middle of that.
    def silence():
        host("nohup bash prove/far.sh 14000 >/dev/null 2>&1 &"); time.sleep(8)
    if FAR != "0":
        rounds("the pool silent for 8 s, then the server gone", 1, silence)
        must("./install.sh"); fresh(space="far"); reached(); clients = Load("/tmp/stall.tsv"); time.sleep(2); silence(); time.sleep(20); pool(FAR); time.sleep(8); clients.stop(); r = after("/tmp/stall.tsv")
        rec("the pool silent for a while", dict(said=[line for line in said(40).splitlines() if "waited" in line or "leave again" in line][-2:], told=r["told"], gone=r["gone"])); good &= r["gone"] == 0

        # The way out. The clients have been waiting for a while, each on the connection it began with; and virtax's worker, that
        # has our unit started with it, does not bring the gates back.
        must("./install.sh"); fresh(space="far"); reached(); clients = Load("/tmp/off.tsv"); time.sleep(2); silence(); began = time.monotonic(); must(f"{OURS} off"); took = time.monotonic() - began; time.sleep(4)
        first = next((x[2] for x in told("/tmp/off.tsv") if x[2] > began), None); must("systemctl restart virtax-worker"); time.sleep(3); off = host(f"{OURS} status"); must(f"{OURS} on"); time.sleep(2); on = host(f"{OURS} status")
        rec("switched off while the pool is silent", dict(first_reply_after_ms=first and round((first - began) * 1e3), took_ms=round(took * 1e3), off=off, on=on.splitlines()[:3])); good &= bool(first) and first - began < 1 and off.startswith("off") and "virtax-x" in on
        pool(FAR); time.sleep(8); clients.stop()

    # A third disk, that has something in it and is not written any more, does not keep the machine from being heard.
    must("./install.sh"); idle = vx("disk", "create", "1G", "--name", "idle")["id"]; vx("disk", "wait", idle, js=False); vx("machine", "plug", M, "block", "idle", idle)
    ex(M, "sh", "-c", r"""for i in $(seq 60); do for d in /sys/block/vd*; do n=${d##*/}; grep -q "^/dev/$n" /proc/mounts || [ $(cat $d/size) != 2097152 ] || last=$n; done; [ -b "/dev/$last" ] && break; sleep .25; done
        [ -b "/dev/$last" ] || { grep . /sys/block/*/size; ls -l /dev/vd*; cat /proc/mounts; exit 1; } >&2; dd if=/dev/urandom of=/dev/$last bs=1M count=32 conv=fsync""")
    r = round_(True, 9); good &= r["gone"] == 0
    rec("with a disk nobody writes to, with aftersync", dict(told=r["told"], gone=r["gone"], a_client_is_answered_after_s=reached())); print(host(f"{OURS} status"))
except Exception as e: went_wrong(e)
print(said(30)); end(good)

"""aftersync, installed as a server's owner has it, while virtax itself is changed to a newer release; a machine whose database
writes to two disks, through deaths of the server; and what is said when the pool does not answer.

change.py OUT NEWER"""
import json, os, re, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT, NEWER = sys.argv[1], sys.argv[2]
FAR, WHO = os.environ.get("FAR"), os.environ["SUDO_USER"]
OURS, HOME = "/usr/local/bin/aftersync", "/var/lib/aftersync"
said = lambda n=6: host(f"journalctl -u aftersync -n {n} --no-pager -o cat")
runs = lambda: re.search(r"\d+\.\d+\.\d+", host("grep -m1 version /home/%s/one/cluster.toml" % WHO))[0]


def newer():
    vx("machine", "stop", M, "--wait"); must(f"sed -i 's/^version = .*/version = \"{NEWER}\"/' ~{WHO}/one/cluster.toml")
    out = must(f"su - {WHO} -c 'cd one && ./virtax-install up cluster.toml'", timeout=400); vx("machine", "start", M, "--wait"); return out[-700:]


def dies():
    """The server and its disk go, and it boots again as an installed one does."""
    kill_all(); host("systemctl kill -s KILL aftersync; systemctl stop aftersync aftersync-mend"); host(f"rm -f {HOME}/closed; {OURS} off; rm -rf {LAYERS}/*")
    path = f"{HOME}/open.json"; state = json.load(open(path)); state["boot"] = "the boot before"; json.dump(state, open(path, "w"))


def round_(on, k):
    if not on: must(f"systemctl disable --now aftersync aftersync-mend; {OURS} off")
    reached(); path = f"/tmp/two-{int(on)}{k}.tsv"; clients = load(path); time.sleep(4 + k * .4); gates = host(f"{OURS} status"); dies() if on else (kill_all(), host(f"rm -rf {LAYERS}/*")); stop(clients)
    must(f"systemctl start {UNITS}" + (" aftersync" if on else "")); ready(); r = after(path) | dict(sound=sound()); print(gates, flush=True); q("truncate t"); time.sleep(1); return r


try:
    rec("at first", dict(release=runs(), installed=must("./install.sh").splitlines()[-1], fits=must(f"{OURS} check")))
    reached(); path = "/tmp/before.tsv"; clients = load(path); time.sleep(3); stop(clients); print(newer()); ready(); r = after(path)
    rec("changed under it", dict(release=runs(), fits=must(f"{OURS} check"), told=r["told"], gone=r["gone"], ours=host("systemctl is-active aftersync aftersync-mend").split())); print(host(f"{OURS} status"), said())
    second = vx("disk", "create", "2G", "--name", "second")["id"]; vx("disk", "wait", second, js=False); vx("machine", "plug", M, "block", "second", second, "--mount", "/second")
    ex(M, "sh", "-c", "for i in $(seq 50); do mountpoint -q /second && break; sleep .2; done; mkdir -p /second/t && chown postgres /second/t")
    q("create tablespace far location '/second/t'"); q("alter table t set tablespace far"); q("alter index t_pkey set tablespace far"); q("alter system set checkpoint_timeout = '30s'"); q("select pg_reload_conf()"); ex(M, "sync"); time.sleep(3)
    print(host(f"{OURS} status"))
    if FAR: print(host(f"bash prove/far.sh {FAR}"))
    if FAR:
        reached(); path = "/tmp/stall.tsv"; clients = load(path); time.sleep(2); host("bash prove/far.sh 14000 & sleep 32"); print(host(f"{OURS} status")); host(f"bash prove/far.sh {FAR}", timeout=100); time.sleep(8); stop(clients)
        rec("the pool did not answer for a while", dict(said=[l for l in said(40).splitlines() if "waited" in l or "leaves again" in l][-4:], gone=after(path)["gone"])); q("truncate t")
    for on, name in ((True, "with aftersync"), (False, "plain virtax")):
        rs = [round_(on, k) for k in range(3 if on else 2)]
        for what in ("told", "gone", "sound"): rec(f"two disks, the server and its disk gone, {name}: {what}", [r[what] for r in rs])
        if on:     # a third disk, that has something in it and is not written any more, does not keep the machine from being heard
            idle = vx("disk", "create", "1G", "--name", "idle")["id"]; vx("disk", "wait", idle, js=False); vx("machine", "plug", M, "block", "idle", idle)
            ex(M, "sh", "-c", r"""for i in $(seq 60); do for d in /sys/block/vd*; do n=${d##*/}; grep -q "^/dev/$n" /proc/mounts || [ $(cat $d/size) != 2097152 ] || last=$n; done; [ -b "/dev/$last" ] && break; sleep .25; done
                [ -b "/dev/$last" ] || { grep . /sys/block/*/size; ls -l /dev/vd*; cat /proc/mounts; exit 1; } >&2; dd if=/dev/urandom of=/dev/$last bs=1M count=32 conv=fsync""")
            r = round_(True, 9); time.sleep(5); rec("with a disk nobody writes to, the server and its disk gone, with aftersync", dict(told=r["told"], gone=r["gone"], a_client_is_answered_after_s=reached())); print(host(f"{OURS} status"))
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(said(30), host(f"{OURS} status; vx machine list; systemctl --no-pager --plain list-units 'virtax*' 'aftersync*'; journalctl -u virtax-storage -u virtax-worker -u virtax-control -p warning -n 30 --no-pager -o cat | cut -c1-400"))
save(OUT)
sys.exit("FAILED" in RES)

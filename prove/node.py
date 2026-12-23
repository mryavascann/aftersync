"""The server that a virtax node runs on: how it dies, how it comes back, how far its pool is, and aftersync on it."""
import fcntl, json, os, re, struct, subprocess, time

from logs import LAYERS, behind
from vx import ABOUT, RES, rec

KEEP, HOME = "/var/lib/virtax", "/var/lib/aftersync"
OURS = os.environ.get("AFTERSYNC", "target/release/aftersync")
PLAIN, WITH = "plain virtax", "with aftersync"


def host(command, timeout=120):
    r = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=timeout)
    return (r.stdout + r.stderr).strip()


def must(command, timeout=120):
    """As `host`, for what the rest of an experiment stands on."""
    r = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=timeout)
    if r.returncode: raise RuntimeError(f"{command} -> {r.returncode}: {(r.stdout + r.stderr)[-600:]}")
    return (r.stdout + r.stderr).strip()


def forget():
    """Takes our side out of the kernel as a power cut does: the packets that waited are gone with it, and nothing is noted."""
    for card in re.findall(r"\bas\d+(?=@)", host("ip -br link")): must(f"ip link del {card}")
    must(f"{OURS} --home /run/no-such-home off")


UNITS = " ".join(host("systemctl list-units --plain --no-legend --type=service 'virtax*' | awk '{print $1}'").split())
SOURCE = host(f"findmnt -no SOURCE {KEEP}")
print(UNITS, "on", SOURCE, host(f"findmnt -no FSTYPE,OPTIONS {KEEP}"))


class Ours:
    """aftersync as it runs on a server: its program beside virtax, its gates in the kernel. Or nothing of it, when not `on`."""
    log = open("/tmp/aftersync.log", "a")

    def __init__(self, on):
        self.on, self.p = on, None
        if on: self.start()

    def start(self):
        self.p = subprocess.Popen([OURS, "run"], stdout=self.log, stderr=self.log)
        for _ in range(400):
            # And until all is in the pool that was said while there was no gate.
            if (found := self.gates()) and "not told yet" not in found and not os.path.exists(f"{HOME}/loose"): return
            time.sleep(.05)
        raise RuntimeError("no gate: " + self.gates() + host("tail -n 20 /tmp/aftersync.log"))

    def status(self): return host(f"{OURS} status")

    def gates(self): return "\n".join(line for line in self.status().splitlines() if line.startswith("virtax-x"))

    def kill(self):
        if self.p: self.p.kill(); self.p.wait(); self.p = None

    def reboot(self):
        """All the server's memory held is gone, and it comes up as a server that booted again."""
        self.kill(); forget()

    def mend(self):
        other_boot()
        return must(f"{OURS} mend")


def other_boot():
    """What aftersync noted is from the boot before: the kernel here never went down. When it was noted stays as it was."""
    path, closed = f"{HOME}/open.json", f"{HOME}/closed"
    if not os.path.exists(path): return
    at, state = os.stat(path), json.load(open(path)); before, state["boot"] = state["boot"], f"a boot that ended {time.time_ns()}"
    if os.path.exists(closed) and open(closed).read() == before:
        with open(closed, "w") as f: f.write(state["boot"])
    with open(path, "w") as f: json.dump(state, f)
    os.utime(path, ns=(at.st_atime_ns, at.st_mtime_ns))


def by_hand():
    """Lets us stop the unit that mends, as systemd does when a server goes down. A server's owner is refused that."""
    must("""mkdir -p /run/systemd/system/aftersync-mend.service.d && printf '[Unit]\nRefuseManualStop=no\n' > /run/systemd/system/aftersync-mend.service.d/by-hand.conf && systemctl daemon-reload""")


def one_disk():
    """What aftersync notes is on the disk that dies, as on a server that has one."""
    os.makedirs(f"{KEEP}/.aftersync", exist_ok=True); os.makedirs(HOME, exist_ok=True)
    if not os.path.ismount(HOME): must(f"mount --bind {KEEP}/.aftersync {HOME}")


def power_off():
    """ext4 goes down at once, and its own log is not flushed: what was not synced is not there afterwards."""
    if not os.path.ismount(KEEP): raise SystemExit(f"{KEEP} is not a file system of its own: this would take the whole server down")
    fd = os.open(KEEP, os.O_RDONLY); fcntl.ioctl(fd, 0x8004587D, struct.pack("I", 2)); os.close(fd)


def kill_all():
    """All of virtax at once, the storage server first: nothing more gets to the pool while the others die."""
    others = " ".join(u for u in UNITS.split() if "storage" not in u)
    host(f"systemctl kill -s KILL virtax-storage.service {others}; pkill -9 virtax-vmm; systemctl stop {UNITS}; pkill -9 '^virtax-(vmm|worker|control|ingress)'; true")


def die(kind, ours):
    """The server is gone in the middle of what it was doing.

    gone: with all it had of its machines' disks. What the control node knows is kept, and the pool.
    anything else: the power goes, and what was not synced to its disk is lost."""
    if kind != "gone": power_off()
    kill_all(); time.sleep(.5); ours.reboot()


def come_back(kind, ours, frozen={}):
    """The server starts again. `frozen`: layers of so many files at most, whose marks of what the pool has are not there. virtax
    does not sync a mark, and so a power cut may leave none. Then only aftersync's notes tell that the pool may have the layer."""
    if kind == "gone": host(f"rm -rf {LAYERS}/*")
    else:
        apart = os.path.ismount(HOME)
        if apart: must(f"umount {HOME}")
        host(f"for i in 1 2 3 4 5 6 7 8; do umount {KEEP} && break; fuser -km {KEEP}; sleep .5; done"); must(f"mount {SOURCE} {KEEP}")
        if apart: one_disk()
    for name in frozen: host(f"rm -f {LAYERS}/{name}/pushed")
    SEEN["at the start"] = host(f"date -u +%FT%T.%N; cat {HOME}/open.json; ls -la --time-style=full-iso {HOME}; ls -lasR --time-style=full-iso {LAYERS}")
    mended = ours.mend() if ours.on else ""
    SEEN["mended"], SEEN["since"] = mended, host("date '+%F %T'").strip()
    SEEN["after mending"] = host(f"cat {HOME}/open.json; ls -lasR --time-style=full-iso {LAYERS}")
    for name, files in frozen.items():
        begins = int.from_bytes(open(f"{LAYERS}/{name}/layer", "rb").read()[24:32], "little")
        if begins != files << 26: raise RuntimeError(f"the record of {name} says that this server's part begins at {begins}")
        print(f"{name}: its record says that its first {files} files are not here", flush=True)
    must(f"systemctl start {UNITS}"); trim()
    return mended


def trim():
    """The node's file system is a sparse file here: what was removed in it gives its room back, or this server's disk fills."""
    print(host(f"fstrim {KEEP}; df -h --output=avail / | tail -1"), "free on this server", flush=True)


def pool(delay):
    """The pool answers so many ms later from now on. Notes how long a synced write to it takes then."""
    if not os.path.exists("/dev/mapper/far"): return
    said = must(f"bash prove/far.sh {delay}"); print(said, flush=True)
    if took := re.search(r"takes ([\d.]+) ms", said): ABOUT["a_synced_write_to_the_pool_ms"] = float(took[1])


def pool_said():
    """What the storage server said of a pool with too little room in it. Nothing, when there was room all along."""
    return host("journalctl -u virtax-storage --no-pager -o cat | grep -E 'waits for room in the pool|segments free' | tail -2 | cut -c1-400")


def roomy():
    """A pool that is full makes writes wait and loses more with plain virtax: nothing that is measured then counts."""
    if said := pool_said(): raise RuntimeError(f"the pool has too little room: {said}")


def by_turns(times):
    """Plain virtax and aftersync in turns, and each of them first as often as the other."""
    return [(k, on) for k in range(times) for on in ((False, True) if k % 2 == 0 else (True, False))]


def storage_said(what, last=5):
    lines = host(f"journalctl -u virtax-storage -n 200 --no-pager -o cat | grep -E '{what}' | tail -{last} | cut -c1-420")
    return re.sub(r"\x1b\[[0-9;]*m", "", lines)


def went_wrong(error):
    """Notes that an experiment did not get to its end, and where everybody stood."""
    import traceback
    traceback.print_exception(error); rec("FAILED", repr(error)[:1500])
    print(host(f"tail -n 40 /tmp/aftersync.log; {OURS} status; vx machine list; systemctl --no-pager --plain list-units 'virtax*' 'aftersync*'; "
               "journalctl -u aftersync -u virtax-storage -u virtax-worker -u virtax-control -p warning -n 40 --no-pager -o cat | cut -c1-400"))
    print(host("""for p in $(pgrep -f 'virtax-worker|virtax-vmm|aftersync run'); do echo "== $p $(tr '\\0' ' ' </proc/$p/cmdline | cut -c1-90)";
      for t in /proc/$p/task/*; do w=$(cat $t/wchan); s=$(awk '/^State/{print $2}' $t/status); case "$w" in futex_*|ep_poll|do_epoll*|hrtimer*|0) [ $s = D ] || continue;; esac; echo "$s $(cat $t/comm) $w"; done; done | cut -c1-200 | head -60; dmesg | tail -15"""))


SEEN = {}


def closely(m, ready):
    """All there is to know about a machine that did not come back as it was."""
    def look(title, command): print(f"\n===== {title}\n" + re.sub(r"\x1b\[[0-9;]*m", "", host(command + " 2>&1")), flush=True)
    for title, seen in SEEN.items(): print(f"\n===== {title}\n{seen}", flush=True)
    look("storage and worker", f"journalctl -u virtax-storage -u virtax-worker -u virtax-control --since '{SEEN['since']}' --no-pager -o cat | cut -c1-900 | head -220")
    look("layers", "virtax-control --config /etc/virtax/control.toml layers")
    look("files now", f"cat {HOME}/open.json; ls -lasR --time-style=full-iso {LAYERS}")
    look("console", f"timeout 10 vx machine logs {m} | tail -60")
    look("machine", f"timeout 10 vx machine show {m} --json")
    for words in ("/bin/busybox ls -la / /bin", "/bin/sh -c 'ls -la / | head -40'", "busybox sh -c 'mount; ls -la /'", "ls /"): look(words, f"timeout 20 vx machine exec {m} --no-terminal -- {words} | head -60")
    host(f"mkdir -p out/then && cp -a --sparse=always {LAYERS} out/then/layers; cp -a --sparse=always {KEEP}/storage/aftersync-aside out/then/aside; rm -rf out/then/layers/lyr_* out/then/aside/*/lyr_*; tar -C out -czf out/then.tgz then; rm -rf out/then; ls -la out")
    print("\n===== all that is here is thrown away, and the machine is read from the pool alone", flush=True)
    must(f"systemctl stop {UNITS}"); host("pkill -9 virtax-vmm; sleep 1"); host(f"rm -rf {LAYERS}/*"); must(f"systemctl start {UNITS}")
    try: ready(40); print("THE POOL HAS IT WHOLE", flush=True)
    except Exception as e: print("THE POOL HAS IT BROKEN AS WELL", repr(e)[-300:], flush=True)
    look("storage", "journalctl -u virtax-storage -n 60 --no-pager -o cat | cut -c1-600")

"""The server that a virtax node runs on: how it dies, how it comes back, and aftersync on it."""
import fcntl, json, os, re, struct, subprocess, time

KEEP, LAYERS = "/var/lib/virtax", "/var/lib/virtax/storage/layers"
OURS = os.environ.get("AFTERSYNC", "target/release/aftersync")


def host(command, timeout=120):
    r = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=timeout)
    return (r.stdout + r.stderr).strip()


def must(command, timeout=120):
    """As `host`, for what the rest of an experiment stands on."""
    r = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=timeout)
    if r.returncode: raise RuntimeError(f"{command} -> {r.returncode}: {(r.stdout + r.stderr)[-600:]}")
    return (r.stdout + r.stderr).strip()


UNITS = " ".join(host("systemctl list-units --plain --no-legend --type=service 'virtax*' | awk '{print $1}'").split())
SOURCE = host(f"findmnt -no SOURCE {KEEP}")
print(UNITS, "on", SOURCE, host(f"findmnt -no FSTYPE,OPTIONS {KEEP}"))


class Ours:
    """aftersync as it runs on a server: its program beside virtax, its gates in the kernel."""
    log = open("/tmp/aftersync.log", "a")

    def __init__(self, on):
        self.on, self.p = on, None
        if on: self.start()

    def start(self):
        self.p = subprocess.Popen([OURS, "run"], stdout=self.log, stderr=self.log)
        for _ in range(200):
            if (found := self.gates()) and "not told yet" not in found: return
            time.sleep(.05)
        raise RuntimeError("no gate: " + self.gates() + host("tail -n 20 /tmp/aftersync.log"))

    def status(self): return host(f"{OURS} status")

    def gates(self): return "\n".join(l for l in self.status().splitlines() if l.startswith("virtax-x"))

    def kill(self):
        if self.p: self.p.kill(); self.p.wait(); self.p = None

    def reboot(self):
        """All the server's memory held is gone, and it comes up as a server that booted again."""
        self.kill(); host(f"{OURS} off")

    def mend(self):
        path = "/var/lib/aftersync/open.json"
        if not os.path.exists(path): return ""
        state = json.load(open(path)); state["boot"] = "the boot before"; json.dump(state, open(path, "w"))
        return host(f"{OURS} mend")


def power_off():
    """ext4 goes down at once, and its own log is not flushed: what was not synced is not there afterwards."""
    if not os.path.ismount(KEEP): raise SystemExit(f"{KEEP} is not a file system of its own: this would take the whole server down")
    fd = os.open(KEEP, os.O_RDONLY); fcntl.ioctl(fd, 0x8004587D, struct.pack("I", 2)); os.close(fd)


def kill_all():
    host(f"for u in {UNITS}; do systemctl kill -s KILL $u; done; pkill -9 virtax-vmm; systemctl stop {UNITS}; pkill -9 '^virtax-(vmm|worker|control|ingress)'; true")


def die(kind, ours):
    """The server is gone in the middle of what it was doing. power: what was not synced to its disk is lost; gone: all its disk."""
    if kind != "gone": power_off()
    kill_all(); time.sleep(.5); ours.reboot()


def come_back(kind, ours):
    if kind == "gone": host(f"rm -rf {LAYERS}/*")
    else: host(f"for i in 1 2 3 4 5 6 7 8; do umount {KEEP} && break; fuser -km {KEEP}; sleep .5; done; mount {SOURCE} {KEEP}")
    mended = ours.mend() if ours.on else ""
    host(f"systemctl start {UNITS}"); trim(); return mended


def trim():
    """The node's file system is a sparse file here: what was removed in it gives its room back, or this server's disk fills."""
    print(host(f"fstrim {KEEP}; df -h --output=avail / | tail -1"), "free on this server", flush=True)


def storage_said(what, last=5):
    lines = host(f"journalctl -u virtax-storage -n 200 --no-pager -o cat | grep -E '{what}' | tail -{last} | cut -c1-420")
    return re.sub(r"\x1b\[[0-9;]*m", "", lines)


def pool_said():
    """What the storage server said of a pool with too little room in it. Nothing, when there was room all along."""
    return host("journalctl -u virtax-storage --no-pager -o cat | grep -E 'waits for room in the pool|segments free' | tail -2 | cut -c1-400")


def standing():
    """Where every thread of the storage server, the worker and ours stands."""
    print(host("""for p in $(pgrep -f 'virtax-worker|virtax-vmm|aftersync run'); do echo "== $p $(tr '\\0' ' ' </proc/$p/cmdline | cut -c1-90)";
      for t in /proc/$p/task/*; do w=$(cat $t/wchan); s=$(awk '/^State/{print $2}' $t/status); case "$w" in futex_*|ep_poll|do_epoll*|hrtimer*|0) [ $s = D ] || continue;; esac; echo "$s $(cat $t/comm) $w: $(head -6 $t/stack | sed 's/.*\\] //; s/+.*//' | tr '\\n' ' ')"; done; done | cut -c1-260 | head -120"""))
    print("the pool:", pool_said())
    print(host(f"for p in $(pgrep -f 'aftersync run'); do grep -l fanotify /proc/$p/fdinfo/* | xargs cat; done | head -40; {OURS} status; tail -n 15 /tmp/aftersync.log; dmesg | tail -20"))

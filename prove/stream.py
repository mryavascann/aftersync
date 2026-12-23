"""What the gate costs a machine that sends a lot: a download from it, MB a second, with nothing written and while it writes.

stream.py OUT [TURNS]"""
import statistics as st, subprocess, sys, time

from node import *
from vx import boot, end, ex, flushes, rec, vx

TURNS, SIZE = int(sys.argv[2]) if len(sys.argv) > 2 else 3, 192
GET = "import sys,time,urllib.request as u; t=time.time(); n=0; r=u.urlopen(sys.argv[1], timeout=60)\nwhile b := r.read(1 << 20): n += len(b)\nprint(n / 1e6 / (time.time() - t))"
image, net = boot("docker.io/library/busybox:1.37"), vx("network", "create", "--name", "n")["id"]
M = vx("machine", "create", image, "--name", "sender", "--memory", "768M", "--cpus", "2", "--net", f"eth0={net}", "--wait", "--", "sh", "-c",
       f"mkdir -p /run/w && mount -t tmpfs o /run/w && dd if=/dev/urandom of=/run/w/x bs=1M count={SIZE} && exec httpd -f -p 7000 -h /run/w")["id"]
PORT = vx("port", "allocate", "ports", "tcp", "--to", f"{M}:eth0:7000")["port"]


def rate():
    r = subprocess.run(["ip", "netns", "exec", "clients", sys.executable, "-c", GET, f"http://{os.environ['VIRTAX_API']}:{PORT}/x"], capture_output=True, text=True, timeout=100)
    if r.returncode: raise RuntimeError(r.stderr[-300:])
    return round(float(r.stdout))


def thrown():
    """Frames this server's kernel had no room for on their way through it, and what the machine had to send again."""
    with open("/proc/net/softnet_stat") as f: lost = sum(int(line.split()[1], 16) for line in f)
    names, values = [l.split()[1:] for l in ex(M, "cat", "/proc/net/snmp").splitlines() if l.startswith("Tcp:")]
    return lost, int(values[names.index("RetransSegs")])


WRITE = "while :; do dd if=/dev/zero of=/w bs=16k count=1 conv=fsync,notrunc 2>/dev/null; usleep 20000; done"


try:
    for attempt in range(60):
        try: rate(); break
        except Exception: time.sleep(1)
    one_disk(); pool(os.environ.get("FAR") or 0); all = {(on, writes): [] for on in (False, True) for writes in (False, True)}; often, lost = {False: [], True: []}, {}
    for turn, on in by_turns(TURNS):
        ours = Ours(on)
        for writes in (False, True):
            if writes: w = subprocess.Popen(["vx", "machine", "exec", M, "--no-terminal", "--", "sh", "-c", WRITE], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(1)
            began, had, before = time.monotonic(), flushes(M), thrown(); all[on, writes] += [rate() for _ in range(3)]
            lost.setdefault((on, writes), []).append([b - a for a, b in zip(before, thrown())])
            if writes: often[on].append(round((flushes(M) - had) / (time.monotonic() - began)))
            if writes: w.kill(); host(f"vx machine exec {M} --no-terminal -- killall sh; true"); time.sleep(.5)
        if on: print(ours.status())
        ours.reboot()
    for (on, writes), rates in all.items():
        rec(f"{WITH if on else PLAIN}, {'while it writes 16 KiB and flushes, again and again' if writes else 'nothing written'}, MB a second", dict(median=st.median(rates), worst=min(rates), all=sorted(rates)))
    for (on, writes), n in lost.items(): rec(f"{WITH if on else PLAIN}, {'while it writes' if writes else 'nothing written'}: frames the server's kernel threw away, segments the machine sent again", n)
    rec("flushes a second meanwhile", {WITH if on else PLAIN: n for on, n in often.items()})
except Exception as e: went_wrong(e)
end()

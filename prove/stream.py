"""What the gate costs a machine that sends a lot: a download from it, MB a second, with nothing written and while it writes.

stream.py OUT [TURNS]"""
import statistics as st, subprocess, sys, time, traceback

from node import *
from vx import RES, boot, ex, rec, save, vx

OUT, TURNS, SIZE = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 3, 192
GET = "import sys,time,urllib.request as u; t=time.time(); n=0; r=u.urlopen(sys.argv[1], timeout=60)\nwhile b := r.read(1 << 20): n += len(b)\nprint(n / 1e6 / (time.time() - t))"
image, net = boot("docker.io/library/busybox:1.37"), vx("network", "create", "--name", "n")["id"]
M = vx("machine", "create", image, "--name", "sender", "--memory", "768M", "--cpus", "2", "--net", f"eth0={net}", "--wait", "--", "sh", "-c",
       f"mkdir -p /run/w && mount -t tmpfs o /run/w && dd if=/dev/urandom of=/run/w/x bs=1M count={SIZE} && exec httpd -f -p 7000 -h /run/w")["id"]
PORT = vx("port", "allocate", "ports", "tcp", "--to", f"{M}:eth0:7000")["port"]


def rate():
    r = subprocess.run(["ip", "netns", "exec", "clients", sys.executable, "-c", GET, f"http://{os.environ['VIRTAX_API']}:{PORT}/x"], capture_output=True, text=True, timeout=100)
    if r.returncode: raise RuntimeError(r.stderr[-300:])
    return round(float(r.stdout))


try:
    for attempt in range(60):
        try: rate(); break
        except Exception: time.sleep(1)
    all = {(on, writes): [] for on in (False, True) for writes in (False, True)}
    for turn in range(TURNS):
        for on in (False, True) if turn % 2 == 0 else (True, False):
            ours = Ours(on)
            for writes in (False, True):
                if writes: w = subprocess.Popen(["vx", "machine", "exec", M, "--no-terminal", "--", "sh", "-c", "while :; do dd if=/dev/zero of=/w bs=16k count=1 conv=fsync,notrunc 2>/dev/null; usleep 20000; done"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(1)
                all[on, writes] += [rate() for _ in range(3)]
                if writes: w.kill(); host(f"vx machine exec {M} --no-terminal -- killall sh; true"); time.sleep(.5)
            if on: print(ours.status())
            ours.reboot()
    for (on, writes), rates in all.items(): rec(f"{'with aftersync' if on else 'plain virtax'}, {'while it writes 16 KiB and flushes, 40 times a second' if writes else 'nothing written'}", dict(median=st.median(rates), all=sorted(rates)))
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); standing()
save(OUT)
sys.exit("FAILED" in RES)

"""Our program is killed and started again and again while clients add rows. After every time: does the machine still run
commands, read its disk past every cache, and answer a query? When not, where does everybody stand?

again.py OUT [TIMES]"""
import subprocess, sys, time, traceback

from node import *
from pg import *
from vx import RES, ex, rec, save

OUT, TIMES = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 25
PROBES = {"a command": ["true"], "a read of the disk": ["dd", "if=/dev/vda", "of=/dev/null", "bs=1M", "count=24", "skip=40", "iflag=direct"],
          "a query": ["psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", "select count(*) from t"], "all rows": ["psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", "select who, n from t"]}


def standing():
    """Where every thread of the storage server, the worker and ours stands."""
    print(host("""for p in $(pgrep -f 'virtax-worker|virtax-vmm|aftersync run'); do echo "== $p $(tr '\\0' ' ' </proc/$p/cmdline | cut -c1-90)";
      for t in /proc/$p/task/*; do w=$(cat $t/wchan); s=$(awk '/^State/{print $2}' $t/status); case "$w" in futex_*|ep_poll|do_epoll*|hrtimer*|0) [ $s = D ] || continue;; esac; echo "$s $(cat $t/comm) $w: $(head -6 $t/stack | sed 's/.*\\] //; s/+.*//' | tr '\\n' ' ')"; done; done | cut -c1-260 | head -120"""))
    print(host(f"for p in $(pgrep -f 'aftersync run'); do grep -l fanotify /proc/$p/fdinfo/* | xargs cat; done | head -40; {OURS} status; tail -n 15 /tmp/aftersync.log; dmesg | tail -20"))


try:
    reached(); path = "/tmp/again.tsv"; clients = load(path); ours = Ours(True); time.sleep(2)
    for turn in range(1, TIMES + 1):
        ours.kill(); ours.start(); time.sleep(.7); took = {}
        for name, command in PROBES.items():
            began = time.monotonic()
            try: ex(M, *command, timeout=20)
            except subprocess.TimeoutExpired:
                print(f"turn {turn}: {name} hangs", flush=True); standing(); took[name] = None; break
            took[name] = round((time.monotonic() - began) * 1e3)
        print(turn, took, "answers so far", len(told(path)), flush=True)
        if None in took.values():
            time.sleep(20); standing()
            for name, command in PROBES.items():
                try: ex(M, *command, timeout=10); print(f"later: {name} works", flush=True)
                except subprocess.TimeoutExpired: print(f"later: {name} hangs", flush=True)
            ours.reboot(); print("with ours gone:")
            for name, command in PROBES.items():
                try: ex(M, *command, timeout=20); print(f"{name} works", flush=True)
                except subprocess.TimeoutExpired: print(f"{name} hangs", flush=True)
            rec("FAILED", f"it hung at turn {turn}"); break
    stop(clients)
    if "FAILED" not in RES: rec("kills", TIMES); rec("rows", after(path))
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); standing()
save(OUT)
sys.exit("FAILED" in RES)

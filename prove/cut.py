"""The server dies while eight clients add rows. How many rows had a client been told of that are not there afterwards?

cut.py OUT ROUND...: a ROUND is KIND[+aftersync]xN, and KIND is how the server dies:
  power    what was not synced to its disk is gone, as when the power goes
  quiet    the same, when nothing was being written and the pool had all
  gone     its disk is gone with it: only the pool is left
  copy     as power, right after a copy of the machine was taken
  service  only the storage server dies, and is started again
Run it on a server that has one virtax node and nothing else: node.sh makes one."""
import fcntl, json, os, re, struct, subprocess, sys, threading, time, traceback, statistics as st

from vx import boot, ex, rec, save, vx

OUT, ROUNDS = sys.argv[1], sys.argv[2:]
KEEP, LAYERS = "/var/lib/virtax", "/var/lib/virtax/storage/layers"
OURS = os.environ.get("AFTERSYNC", "target/release/aftersync")
FAR = os.environ.get("FAR")


def host(command, timeout=120):
    r = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=timeout)
    return (r.stdout + r.stderr).strip()


UNITS = " ".join(host("systemctl list-units --plain --no-legend --type=service 'virtax*' | awk '{print $1}'").split())
SOURCE = host(f"findmnt -no SOURCE {KEEP}")
print(UNITS, "on", SOURCE, host(f"findmnt -no FSTYPE,OPTIONS {KEEP}"))


def machine():
    disk, net = boot("docker.io/library/postgres:17-alpine"), vx("network", "create", "--name", "n")["id"]
    return vx("machine", "create", disk, "--name", "pg", "--net", f"eth0={net}", "--memory", "512M", "--env", "POSTGRES_HOST_AUTH_METHOD=trust", "--wait")["id"]


M = machine()


def ready(limit=90):
    began, last = time.time(), ""
    while time.time() - began < limit:
        try:
            if "accepting" in ex(M, "sh", "-c", "pg_isready -h 127.0.0.1 || true"): return round(time.time() - began, 1)
        except Exception as e: last = repr(e)[-300:]
        time.sleep(.3)
    raise RuntimeError(f"not ready: {last}")


def q(statement): return ex(M, "psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", statement).strip()


ready(); time.sleep(1)
q("create table t (who int, n int, primary key (who, n))"); q("create extension if not exists amcheck")
ex(M, "sync")     # the image writes its own settings and never syncs them
PORT = str(vx("port", "allocate", "ports", "tcp", "--to", f"{M}:eth0:5432")["port"])
CLIENTS = ["ip", "netns", "exec", "clients", sys.executable]
KNOCK = "import psycopg,sys; print(psycopg.connect(host=sys.argv[1], port=int(sys.argv[2]), user='postgres', dbname='postgres', connect_timeout=2).execute('select 7').fetchone()[0])"


def reached(limit=60):
    """Until a client outside is answered: after a start the machine is ready before the way to it is."""
    began = time.time()
    while time.time() - began < limit:
        last = subprocess.run([*CLIENTS, "-c", KNOCK, os.environ["VIRTAX_API"], PORT], capture_output=True, text=True)
        if last.stdout.strip() == "7": return round(time.time() - began, 1)
        time.sleep(.3)
    raise RuntimeError("no way in: " + last.stderr[-400:] + host(f"{OURS} status; ip -br a; journalctl -u virtax-ingress -u virtax-worker -n 30 --no-pager -o cat | cut -c1-300"))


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

    def gates(self): return "\n".join(l for l in host(f"{OURS} status").splitlines() if l.startswith("virtax-x"))

    def kill(self):
        if self.p: self.p.kill(); self.p.wait(); self.p = None

    def reboot(self):
        """All the server's memory held is gone, and it comes up as a server that booted again."""
        self.kill(); host(f"{OURS} off")

    def mend(self):
        path = "/var/lib/aftersync/open.json"; state = json.load(open(path)); state["boot"] = "the boot before"; json.dump(state, open(path, "w"))
        return host(f"{OURS} mend")


def load(path): return subprocess.Popen([*CLIENTS, "prove/clients.py", os.environ["VIRTAX_API"], PORT, "8", path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def stop(clients): clients.kill(); host("pkill -f '[c]lients.py'")


def told(path): return [(int(who), int(n), float(at), float(took)) for who, n, at, took in (l.split("\t") for l in open(path) if l.endswith("\n") and l.count("\t") == 3)]


def rows(): return {tuple(map(int, r.split("|"))) for r in q("select who, n from t").splitlines()}


def power_off():
    """ext4 goes down at once, and its own log is not flushed: what was not synced is not there afterwards."""
    fd = os.open(KEEP, os.O_RDONLY); fcntl.ioctl(fd, 0x8004587D, struct.pack("I", 2)); os.close(fd)


def kill_all():
    host(f"for u in {UNITS}; do systemctl kill -s KILL $u; done; pkill -9 -f '[v]irtax-vmm'; systemctl stop {UNITS}; pkill -9 -f '[v]irtax-(vmm|worker|control|ingress)'; true")


def after(path, gone_with=None):
    """What the clients had been told, against what is there."""
    asked = told(path); there = rows(); gone = [x for x in asked if (x[0], x[1]) not in there]
    end = max(x[2] for x in asked)
    return dict(told=len(asked), gone=len(gone), back_ms=round((end - min(x[2] for x in gone)) * 1e3) if gone else 0,
                a_second=round(len(asked) / (end - asked[0][2])), wait_ms=round(st.median(x[3] for x in asked) * 1e3, 2))


def sound():
    """Whether the database itself still finds its table and index whole."""
    try: return q("select bt_index_check('t_pkey', true); select 'yes'").splitlines()[-1]
    except Exception as e: return repr(e)[-300:]


def one(kind, on, k):
    reached(); ours = Ours(on); path = f"/tmp/{kind}{int(on)}{k}.tsv"; clients = load(path); time.sleep(3 + k * .37)
    if kind == "service":
        up = lambda: ex(M, "cat", "/proc/sys/kernel/random/boot_id").strip(); was = up()
        host("systemctl kill -s KILL virtax-storage.service"); time.sleep(8); stop(clients); r = after(path) | dict(same_machine=up() == was); ours.kill()
        host(f"{OURS} off"); print(kind, on, k, r, flush=True); q("truncate t"); return r
    if kind == "copy": vx("machine", "capture", M, "--name", f"p{int(on)}{k}")
    if kind == "quiet": stop(clients); time.sleep(1.5)
    gates = ours.gates()
    if kind != "gone": power_off()
    kill_all(); time.sleep(.5); ours.reboot(); stop(clients)
    if kind == "gone": host(f"rm -rf {LAYERS}/*")
    else: host(f"for i in 1 2 3 4 5 6 7 8; do umount {KEEP} && break; fuser -km {KEEP}; sleep .5; done; mount {SOURCE} {KEEP}")
    mended = ours.mend() if on else ""
    host(f"systemctl start {UNITS}"); back = ready(); r = after(path) | dict(back_s=back, sound=sound())
    print(kind, "aftersync" if on else "plain", k, r, "\n ", gates, "\n ", mended, flush=True)
    print(" ", re.sub(r"\x1b\[[0-9;]*m", "", host("journalctl -u virtax-storage -n 200 --no-pager -o cat | grep -E 'read back from|not served|set aside|frozen|sealed' | tail -5 | cut -c1-420")), flush=True)
    q("truncate t"); time.sleep(1.5); return r


if FAR: time.sleep(8); print(host(f"bash prove/far.sh {FAR}"))     # only now: what the image took to upload is over
try:
    for r in ROUNDS:
        kind, on, n = re.fullmatch(r"(\w+?)(\+aftersync)?x(\d+)", r).groups(); rs = [one(kind, bool(on), k) for k in range(int(n))]
        name = f"{kind}, {'with aftersync' if on else 'plain virtax'}: "
        rec(name + "told", [r["told"] for r in rs]); rec(name + "told and gone", [r["gone"] for r in rs]); rec(name + "the database is sound", [r.get("sound") for r in rs])
        rec(name + "how far back the loss goes, ms", [r["back_ms"] for r in rs]); rec(name + "rows a second, a client waits ms", [[r["a_second"], r["wait_ms"]] for r in rs])
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host(f"tail -n 40 /tmp/aftersync.log; {OURS} status; vx machine list; systemctl --no-pager --plain list-units 'virtax*'; journalctl -u virtax-storage -u virtax-worker -u virtax-control -p warning -n 40 --no-pager -o cat | cut -c1-400"))
print(host("tail -n 25 /tmp/aftersync.log")); save(OUT)
sys.exit("FAILED" in __import__("vx").RES)

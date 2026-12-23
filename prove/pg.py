"""A Postgres in a virtax machine, and clients outside the server that add rows to it."""
import os, statistics as st, subprocess, sys, time

from node import OURS, host
from vx import boot, ex, vx

SESSIONS = 8


def machine(name="pg"):
    disk, net = boot("docker.io/library/postgres:17-alpine", name), vx("network", "create", "--name", f"n-{name}")["id"]
    return disk, vx("machine", "create", disk, "--name", name, "--net", f"eth0={net}", "--memory", "512M", "--env", "POSTGRES_HOST_AUTH_METHOD=trust", "--wait")["id"]


BOOT, M = machine(os.environ.get("MACHINE") or "pg")


def ready(limit=90, m=M):
    """Until the database takes connections. Says how long that was."""
    began, last = time.time(), ""
    while time.time() - began < limit:
        try:
            if "accepting" in ex(m, "sh", "-c", "pg_isready -h 127.0.0.1 || true"): return round(time.time() - began, 1)
        except Exception as e: last = repr(e)[-300:]
        time.sleep(.3)
    raise RuntimeError(f"not ready: {last}")


def q(statement, m=M): return ex(m, "psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", statement).strip()


def fresh(m=M, space=""):
    """A table with nothing in it, whatever became of the one before."""
    q("drop table if exists t", m)
    q(f"create table t (who int, n int, primary key (who, n){' using index tablespace ' + space if space else ''}){' tablespace ' + space if space else ''}", m)


def prepare(m):
    """A table in it, and the port it is reached at."""
    ready(m=m); time.sleep(1)
    fresh(m); q("create extension if not exists amcheck", m)
    ex(m, "sync")     # the image writes its own settings and never syncs them
    return str(vx("port", "allocate", "ports", "tcp", "--to", f"{m}:eth0:5432")["port"])


PORT = prepare(M)
CLIENTS = ["ip", "netns", "exec", "clients", sys.executable]
KNOCK = "import psycopg,sys; print(psycopg.connect(host=sys.argv[1], port=int(sys.argv[2]), user='postgres', dbname='postgres', connect_timeout=2).execute('select 7').fetchone()[0])"


def reached(limit=60, port=PORT):
    """Until a client outside is answered: after a start the machine is ready before the way to it is."""
    began = time.time()
    while time.time() - began < limit:
        last = subprocess.run([*CLIENTS, "-c", KNOCK, os.environ["VIRTAX_API"], port], capture_output=True, text=True)
        if last.stdout.strip() == "7": return round(time.time() - began, 1)
        time.sleep(.3)
    raise RuntimeError("no way in: " + last.stderr[-400:] + host(f"{OURS} status; ip -br a; journalctl -u virtax-ingress -u virtax-worker -n 30 --no-pager -o cat | cut -c1-300"))


class Load:
    """Eight clients that add rows from outside, until they are stopped."""

    def __init__(self, path, port=PORT, rows=1):
        self.path = path; open(path, "w").close()
        self.p = subprocess.Popen([*CLIENTS, "prove/clients.py", os.environ["VIRTAX_API"], port, str(SESSIONS), path, str(rows)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def all_answered(self, within=2):
        """Every one of them is still at it: each was told of a row a moment ago, on the connection it began with."""
        now = time.monotonic(); lately = {who for who, _, at, _ in told(self.path) if at > now - within}
        if len(lately) != SESSIONS or self.p.poll() is not None: raise RuntimeError(f"only {len(lately)} of {SESSIONS} clients were answered in the last {within} s")

    def stop(self):
        """Says what they complained of."""
        self.p.kill(); return self.p.stdout.read().strip()


def told(path): return [(int(who), int(n), float(at), float(took)) for who, n, at, took in (l.split("\t") for l in open(path) if l.endswith("\n") and l.count("\t") == 3)]


def rows(m=M): return {tuple(map(int, r.split("|"))) for r in q("select who, n from t", m).splitlines()}


def after(path, m=M):
    """What the clients had been told, against what is there."""
    asked = told(path); there = rows(m); gone = [x for x in asked if (x[0], x[1]) not in there]
    if not asked: raise RuntimeError("nobody was told of a row")
    end = max(x[2] for x in asked)
    return dict(told=len(asked), gone=len(gone), back_ms=round((end - min(x[2] for x in gone)) * 1e3) if gone else 0,
                a_second=round(len(asked) / (end - asked[0][2])), wait_ms=round(st.median(x[3] for x in asked) * 1e3, 2))


def sound():
    """Whether the database itself still finds the table and its index whole."""
    try: return q("select bt_index_check('t_pkey', true); select 'yes'").splitlines()[-1]
    except Exception as e: return repr(e)[-300:]

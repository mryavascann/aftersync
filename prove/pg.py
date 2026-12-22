"""A Postgres in a virtax machine, and clients outside the server that add rows to it."""
import os, statistics as st, subprocess, sys, time

from node import OURS, host
from vx import boot, ex, vx


def machine(name="pg"):
    disk, net = boot("docker.io/library/postgres:17-alpine", name), vx("network", "create", "--name", f"n-{name}")["id"]
    return disk, vx("machine", "create", disk, "--name", name, "--net", f"eth0={net}", "--memory", "512M", "--env", "POSTGRES_HOST_AUTH_METHOD=trust", "--wait")["id"]


BOOT, M = machine()


def ready(limit=90, m=M):
    began, last = time.time(), ""
    while time.time() - began < limit:
        try:
            if "accepting" in ex(m, "sh", "-c", "pg_isready -h 127.0.0.1 || true"): return round(time.time() - began, 1)
        except Exception as e: last = repr(e)[-300:]
        time.sleep(.3)
    raise RuntimeError(f"not ready: {last}")


def q(statement, m=M): return ex(m, "psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", statement).strip()


def prepare(m):
    """A table in it, and the port it is reached at."""
    ready(m=m); time.sleep(1)
    q("create table t (who int, n int, primary key (who, n))", m); q("create extension if not exists amcheck", m)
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


def load(path, port=PORT): return subprocess.Popen([*CLIENTS, "prove/clients.py", os.environ["VIRTAX_API"], port, "8", path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def stop(clients): clients.kill(); host("pkill -f '[c]lients.py'")


def told(path): return [(int(who), int(n), float(at), float(took)) for who, n, at, took in (l.split("\t") for l in open(path) if l.endswith("\n") and l.count("\t") == 3)]


def rows(m=M): return {tuple(map(int, r.split("|"))) for r in q("select who, n from t", m).splitlines()}


def after(path, m=M):
    """What the clients had been told, against what is there."""
    asked = told(path); there = rows(m); gone = [x for x in asked if (x[0], x[1]) not in there]
    end = max(x[2] for x in asked)
    return dict(told=len(asked), gone=len(gone), back_ms=round((end - min(x[2] for x in gone)) * 1e3) if gone else 0,
                a_second=round(len(asked) / (end - asked[0][2])), wait_ms=round(st.median(x[3] for x in asked) * 1e3, 2))


def sound():
    """Whether the database itself still finds its table and index whole."""
    try: return q("select bt_index_check('t_pkey', true); select 'yes'").splitlines()[-1]
    except Exception as e: return repr(e)[-300:]

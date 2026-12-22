"""A Postgres in a virtax machine, and clients outside the server that add rows to it."""
import os, statistics as st, subprocess, sys, time

from node import OURS, host
from vx import boot, ex, vx


def machine():
    disk, net = boot("docker.io/library/postgres:17-alpine"), vx("network", "create", "--name", "n")["id"]
    return disk, vx("machine", "create", disk, "--name", "pg", "--net", f"eth0={net}", "--memory", "512M", "--env", "POSTGRES_HOST_AUTH_METHOD=trust", "--wait")["id"]


BOOT, M = machine()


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


def load(path): return subprocess.Popen([*CLIENTS, "prove/clients.py", os.environ["VIRTAX_API"], PORT, "8", path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def stop(clients): clients.kill(); host("pkill -f '[c]lients.py'")


def told(path): return [(int(who), int(n), float(at), float(took)) for who, n, at, took in (l.split("\t") for l in open(path) if l.endswith("\n") and l.count("\t") == 3)]


def rows(): return {tuple(map(int, r.split("|"))) for r in q("select who, n from t").splitlines()}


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

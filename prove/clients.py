"""Clients that add rows and write down, outside the server, every row they were told is there. One line for each answer.
clients.py HOST PORT SESSIONS OUT [ROWS]: ROWS rows, each with a flush of its own, for one answer."""
import sys, threading, time

import psycopg

host, port, sessions, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
rows = int(sys.argv[5]) if len(sys.argv) > 5 else 1
MANY = "do $$ begin for i in %d..%d loop insert into t values (%d, i); commit; end loop; end $$"
told, lock = open(out, "w", buffering=1), threading.Lock()
# No row is ever written twice, whatever a disk goes back to: every run of this has names of its own.
FIRST = int(time.time())


def session(who):
    c = psycopg.connect(host=host, port=port, user="postgres", dbname="postgres", autocommit=True, connect_timeout=10)
    n = 0
    while True:
        n += rows
        asked = time.monotonic()
        if rows > 1:
            c.execute(MANY % (n - rows + 1, n, who))
        else:
            c.execute("insert into t values (%s, %s)", (who, n))
        answered = time.monotonic()
        with lock:
            told.write(f"{who}\t{n}\t{answered:.6f}\t{answered - asked:.6f}\n")


def run(who):
    try:
        session(who)
    except Exception as e:
        print(who, type(e).__name__, str(e).splitlines()[0], flush=True)


threads = [threading.Thread(target=run, args=(FIRST + i,), daemon=True) for i in range(sessions)]
for t in threads: t.start()
for t in threads: t.join()

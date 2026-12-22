"""A control for the other experiments: copies are taken of a machine's disk under plain virtax, until its database does not
answer any more. How many does this pool take, and what does the storage server say then?

full.py OUT [MOST]"""
import subprocess, sys, time

from node import *
from pg import *
from vx import RES, ex, rec, save, vx

OUT, MOST = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 60
reached(); clients = load("/tmp/full.tsv"); time.sleep(2); taken, stuck = 0, False
while taken < MOST and not stuck:
    vx("disk", "copy", BOOT); taken += 1; time.sleep(1.5)
    try: ex(M, "psql", "-U", "postgres", "-h", "127.0.0.1", "-Atc", "insert into t values (1000, %d)" % taken, timeout=20)
    except subprocess.TimeoutExpired: stuck = True
rec("copies until its database stopped" if stuck else "copies, and its database still answers", taken)
stop(clients); print(host("journalctl -u virtax-storage -n 4000 --no-pager -o cat | grep -iE 'segments free|room' | tail -5 | cut -c1-500")); save(OUT)

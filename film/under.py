"""Clients that add rows while something else is done to the server, for as long as that takes."""
import time

from node import *
from pg import *

pool(os.environ.get("FAR") or 0); reached(); clients = Load("/tmp/under.tsv")
time.sleep(60); clients.all_answered(); clients.stop(); r = after("/tmp/under.tsv"); print("under the installer:", r)
vx("machine", "stop", M, "--wait")     # the next film has a machine of its own
raise SystemExit(bool(r["gone"]))

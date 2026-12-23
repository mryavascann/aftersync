"""Programs people run, as they come, in a machine each. How long do an upload of a small file to Nextcloud, a new issue in Gitea
and a row in Postgres take? And is what they said is stored there after the server died?

apps.py OUT [WORKER]    how long, by turns. WORKER is virtax's worker with the change flush-waits.py makes, to compare with: there
                        every flush waits for the pool
apps.py OUT cuts        Gitea's issues after the server died with its disks. And of Nextcloud, whether its files are there when
                        nothing but its machine died: it does not have what it stores synced, so that no disk can keep it"""
import json, os, subprocess, sys, time

from logs import behind
from node import *
from vx import boot, end, ex, flushes, rec, spread, vx

CUTS = "cuts" in sys.argv
WAITS = sys.argv[2] if len(sys.argv) > 2 and not CUTS else None
HOST, BIN = os.environ["VIRTAX_API"], "/usr/local/bin/virtax-worker"
OUTSIDE = ["ip", "netns", "exec", "clients", sys.executable, "prove/ask.py"]
APPS = {"nextcloud": ("docker.io/library/nextcloud:latest", 80, "1G", ["SQLITE_DATABASE=nc", "NEXTCLOUD_ADMIN_USER=lab", "NEXTCLOUD_ADMIN_PASSWORD=lab-only-1", f"NEXTCLOUD_TRUSTED_DOMAINS={HOST}"]),
        "gitea": ("docker.io/gitea/gitea:latest", 3000, "512M", ["GITEA__security__INSTALL_LOCK=true"])}
M, PORT, NEXT = {}, {}, {a: 1 for a in APPS}


def until(act, limit=240):
    began = time.time()
    while True:
        try: return act()
        except Exception as e:
            if time.time() - began > limit: raise RuntimeError(f"not after {limit} s: {e!r}"[-700:])
            time.sleep(1)


def ask(app, path, *rest, timeout=150):
    r = subprocess.run([*OUTSIDE, app, HOST, PORT[app], path, *map(str, rest)], capture_output=True, text=True, timeout=timeout)
    if r.returncode: raise RuntimeError(f"{app}: {r.stderr[-500:]}")
    return r.stdout


def begin(app):
    image, port, memory, env = APPS[app]; disk, net = boot(image, app), vx("network", "create", "--name", f"n-{app}")["id"]
    M[app] = vx("machine", "create", disk, "--name", app, "--net", f"eth0={net}", "--memory", memory, *[x for e in env for x in ("--env", e)], "--wait")["id"]
    PORT[app] = str(vx("port", "allocate", "ports", "tcp", "--to", f"{M[app]}:eth0:{port}")["port"])


def first(app):
    """The program has set itself up, and stores a first thing."""
    if app == "gitea":
        until(lambda: ex(M[app], "su", "git", "-c", "gitea admin user create --admin --username lab --password lab-only-1 --email lab@example.com --must-change-password=false --config /data/gitea/conf/app.ini"))
        make = "import sys,urllib.request,base64; urllib.request.urlopen(urllib.request.Request(sys.argv[1]+'/api/v1/user/repos', b'{\"name\":\"r\",\"auto_init\":true}', {'Content-Type':'application/json','Authorization':'Basic '+base64.b64encode(b'lab:lab-only-1').decode()}), timeout=20)"
        until(lambda: subprocess.run(["ip", "netns", "exec", "clients", sys.executable, "-c", make, f"http://{HOST}:{PORT[app]}"], check=True, capture_output=True))
    until(lambda: ask(app, "/tmp/first.tsv", 0, 1)); ex(M[app], "sync")


def times(app, count=25):
    """One client, one thing after the other, each on a connection of its own: from before it connects until it has the answer.
    And how often the machine flushed its disk for each, by its own kernel's count."""
    path = f"/tmp/{app}-{time.monotonic():.0f}.tsv"; had = flushes(M[app]); ask(app, path, NEXT[app], count + 3); NEXT[app] += count + 3
    with open(path) as f: return spread([float(line.split("\t")[2]) * 1e3 for line in list(f)[3:]]) | dict(flushes_each=round((flushes(M[app]) - had) / (count + 3), 1))


def rows(seconds=8):
    """The eight clients of cut.py, each with a row after the other: how long each waits for its answer, and how many rows that is."""
    path = f"/tmp/rows-{time.monotonic():.0f}.tsv"; pg.reached(); pg.fresh(); had = flushes(pg.M); load = pg.Load(path); time.sleep(seconds); load.all_answered(); load.stop()
    all_ = pg.told(path); took = [t for *_, t in all_]
    return spread([t * 1e3 for t in took]) | dict(flushes_each=round((flushes(pg.M) - had) / len(all_), 1), a_second=round(len(all_) / (all_[-1][2] - all_[0][2])))


def wear(which):
    host(f"systemctl stop {UNITS}"); must(f"install -m 755 {which} {BIN}"); must(f"systemctl start {UNITS}")
    for app in APPS: until(lambda: ask(app, "/tmp/first.tsv", 10_000 + int(time.time()) % 100_000, 1))


def cut(app, on, k, clients=1, machine_only=False):
    """The server dies while things are being stored. Or only the machine does, and all it wrote to its disk stays."""
    ours = Ours(on); paths = [f"/tmp/cut-{app}-{int(on)}-{k}-{i}.tsv" for i in range(clients)]
    asking = [subprocess.Popen([*OUTSIDE, app, HOST, PORT[app], path, str(NEXT[app] + 1000 * i), "0"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT) for i, path in enumerate(paths)]
    time.sleep(12 + k * .37); left = behind()
    if any(p.poll() is not None for p in asking): raise RuntimeError(f"a client of {app} ended before the server died")
    if machine_only: host("pkill -9 virtax-vmm")
    else: die("gone", ours)
    for p in asking: p.kill()
    NEXT[app] += 1000 * clients
    if not machine_only: come_back("gone", ours)
    else:       # virtax takes a while to see that they are dead, and starts none that it holds for running
        for m in M.values(): until(lambda: must(f"vx machine start {m} --wait"), 60)
    rs = [json.loads(until(lambda: ask(app, path, "check"))) for path in paths]; roomy()
    r = dict(told=sum(r["told"] for r in rs), gone=sum(len(r["gone"]) for r in rs), behind_kib=left)
    if not r["told"]: raise RuntimeError(f"{app} said of nothing that it is stored")
    return r


good, found = True, {}
try:
    for app in APPS: begin(app)
    for app in APPS: first(app)
    print("both are set up"); one_disk(); time.sleep(10); pool(os.environ.get("FAR") or 0); trim()
    if CUTS:
        rec("nextcloud, only its machine died, plain virtax", cut("nextcloud", False, 0, machine_only=True))
        print(ex(M["nextcloud"], "sh", "-c", "cd /var/www/html/data/lab/files && ls -ls | tail -8"))
        for k, on in by_turns(3):
            side = WITH if on else PLAIN; r = cut("gitea", on, k, 8); found.setdefault(side, []).append(r)
            for what, name in dict(told="told", gone="told and gone", behind_kib="KiB the pool did not have when it died").items(): rec(f"gitea, {side}: {name}", [x[what] for x in found[side]])
            if on: good &= r["gone"] == 0
    else:
        import pg       # a third machine
        for k, on in by_turns(2):
            ours = Ours(on)
            for app in APPS: rec(f"{app}, {WITH if on else PLAIN}, ms, {k + 1}", times(app))
            rec(f"postgres, {WITH if on else PLAIN}, ms, {k + 1}", rows())
            print(ours.status()); ours.reboot()
        if WAITS:
            host(f"cp -p {BIN} /tmp/worker-plain"); wear(WAITS)
            for k in (1, 2):
                for app in APPS: rec(f"{app}, every flush waits, ms, {k}", times(app))
                rec(f"postgres, every flush waits, ms, {k}", rows())
            wear("/tmp/worker-plain")
except Exception as e:
    went_wrong(e); print(host("; ".join(f"timeout 5 vx machine logs {m} | tail -25" for m in M.values())))
end(good)

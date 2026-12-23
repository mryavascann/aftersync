"""Programs people run, as they come, in a machine each: how long an upload to Nextcloud and a new issue in Gitea take, and
whether what they said is stored is there after the server died.

apps.py OUT [WORKER | cuts]: with `cuts` only the second is asked, of eight clients of Gitea at once; and of Nextcloud whether
its files are there when nothing but the machine died, for it does not have what it stores synced. WORKER is virtax's worker with the change flush-waits.py makes, to compare with: there every flush waits
for the pool."""
import json, os, statistics as st, subprocess, sys, time, traceback

from node import *
from vx import RES, boot, ex, rec, save, vx

OUT, CUTS = sys.argv[1], "cuts" in sys.argv
WAITS = sys.argv[2] if len(sys.argv) > 2 and not CUTS else None
FAR, HOST, BIN = os.environ.get("FAR"), os.environ["VIRTAX_API"], "/usr/local/bin/virtax-worker"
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
    path = f"/tmp/{app}-{time.monotonic():.0f}.tsv"; ask(app, path, NEXT[app], count + 3); NEXT[app] += count + 3
    took = sorted(float(l.split("\t")[2]) * 1e3 for l in list(open(path))[3:]); return dict(median_ms=round(st.median(took), 1), p90_ms=round(took[int(len(took) * .9)], 1))


def wear(which):
    host(f"systemctl stop {UNITS}"); must(f"install -m 755 {which} {BIN}"); must(f"systemctl start {UNITS}")
    for app in APPS: until(lambda: ask(app, "/tmp/first.tsv", 10_000 + int(time.time()) % 100_000, 1))


def cut(app, on, k, clients=1, kind="gone"):
    """The server and its disk go while things are being stored. machine: the machine dies, and all it wrote is there."""
    ours = Ours(on); paths = [f"/tmp/cut-{app}-{int(on)}-{k}-{i}.tsv" for i in range(clients)]
    asking = [subprocess.Popen([*OUTSIDE, app, HOST, PORT[app], path, str(NEXT[app] + 1000 * i), "0"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT) for i, path in enumerate(paths)]
    time.sleep(12 + k * .37); full = pool_said()
    if kind == "gone": die(kind, ours)
    else: kill_all()
    for p in asking: p.kill()
    NEXT[app] += 1000 * clients
    if kind == "gone": come_back(kind, ours)
    else: host(f"systemctl start {UNITS}")
    rs = [json.loads(until(lambda: ask(app, path, "check"))) for path in paths]; return dict(told=sum(r["told"] for r in rs), gone=sum(len(r["gone"]) for r in rs), pool=full)


try:
    for app in APPS: begin(app)
    for app in APPS: first(app)
    print("both are set up"); time.sleep(10)
    if FAR: print(host(f"bash prove/far.sh {FAR}"))
    trim()
    for turn in () if CUTS else (1, 2):
        for app in APPS: rec(f"{app}, plain virtax, {turn}", times(app))
        ours = Ours(True)
        for app in APPS: rec(f"{app}, with aftersync, {turn}", times(app))
        print(ours.status()); ours.reboot()
    if WAITS:
        host(f"cp -p {BIN} /tmp/worker-plain"); wear(WAITS)
        for turn in (1, 2):
            for app in APPS: rec(f"{app}, every flush waits, {turn}", times(app))
        wear("/tmp/worker-plain")
    if CUTS:
        rec("nextcloud, only the machine died, plain virtax", cut("nextcloud", False, 0, kind="machine"))
        print(ex(M["nextcloud"], "sh", "-c", "cd /var/www/html/data/lab/files && ls -ls | tail -8"))
        for on in (True, False):     # in this order: after the second it may not come up again
            for k in range(3):
                name = f"gitea, eight clients, the server and its disk gone, {'with aftersync' if on else 'plain virtax'}, {k + 1}"
                try: rec(name, cut("gitea", on, k, 8))
                except RuntimeError as e: rec(name, dict(does_not_come_back=str(e)[-160:], logs=host(f"timeout 8 vx machine logs {M['gitea']} 2>&1 | tail -12 | cut -c1-300"))); break
except Exception as e:
    traceback.print_exc(); rec("FAILED", repr(e)[:1500]); print(host(f"{OURS} status; tail -n 30 /tmp/aftersync.log; vx machine list; " + "; ".join(f"timeout 5 vx machine logs {m} | tail -25" for m in M.values())))
save(OUT)
sys.exit("FAILED" in RES)

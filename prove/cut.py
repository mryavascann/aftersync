"""The server dies while eight clients add rows. How many rows had a client been told of that are not there afterwards?

cut.py OUT KINDxN...: every KIND is done N times with plain virtax and N times with aftersync, by turns. How the server dies:
  gone     with all it had of its machines' disks: only the pool is left, and what the control node knows
  store    with all the storage server and aftersync had there. virtax then stops the machine, and refuses its disk, as the pool may
           lack what was written last. That is seen first; then the storage server is told to go on with what the pool has
  silent   as gone, when the pool had not answered for 3 s
  power    what was not synced to its disk is lost
  copy     the same, right after a copy of the machine was taken
  quiet    the same, when nothing was being written any more and the pool had all
  alone    as gone, while aftersync's own program was dead already; with aftersync only
  stuck    as power, while the pool did not answer and the machine's disk was copied twice, with 150 MB written before the second
           copy; the pool answers again afterwards
  whole    as stuck, but aftersync's own program is dead before the pool answers again, and the power goes when the pool has the
           copied layers whole: neither aftersync's notes say so, nor virtax's marks. All of the disk is read afterwards, 200 MB
           are written, and the power goes once more; with aftersync only
  off      as power, 4 s after aftersync was switched off: not more may be gone than with plain virtax
Run it on a server that has one virtax node and nothing else: node.sh makes one."""
import json, os, re, subprocess, sys, time

from logs import LAYERS, behind
from node import *
from pg import *
from vx import end, rec, vx

ROUNDS = [re.fullmatch(r"(\w+?)x(\d+)", r).groups() for r in sys.argv[2:]]
STORE = os.path.dirname(LAYERS)
LISTING = "virtax-control --config /etc/virtax/control.toml layers"
KEPT = dict(told="told", gone="told and gone", sound="the table and its index are whole", behind_kib="KiB the pool did not have when it died",
            back_ms="how far back the loss goes, ms", a_second="rows a second", wait_ms="a client waits, ms", back_s="until the database takes connections again, s")


def all_in_the_pool(limit=60):
    """Until the pool has all, and has had it for a second. A database goes on writing for itself now and then."""
    began = since = time.time()
    while time.time() - since < 1:
        if behind(): since = time.time()
        if time.time() - began > limit: raise RuntimeError(f"the pool still lacks {behind()} KiB")
        time.sleep(.02)


def killed_at_the_note(ours, limit=10):
    """Kills aftersync as soon as it has noted a layer of two files or more as frozen, before it has it on this server's disk whole.
    Says which, and how many files it says they have at most."""
    def noted(): return {n: here["frozen"] for n, here in json.load(open(f"{HOME}/open.json"))["layers"].items() if isinstance(here, dict)}
    began = time.time()
    while max(noted().values(), default=0) < 18:
        if time.time() - began > limit: raise RuntimeError(f"no layer of two files was noted as frozen: {noted()}")
        time.sleep(.001)
    ours.kill(); frozen = noted()
    if max(frozen.values(), default=0) < 18: raise RuntimeError("the layer was whole here before aftersync died")
    return frozen


def whole_there(names, limit=60):
    began = time.time()
    while time.time() - began < limit:
        whole = {x.split("\t")[0].replace(".", "%2e") for x in must(LISTING).splitlines() if re.search(r"\tfrozen\tyes\t", x)}
        if names <= whole: return
        time.sleep(.01)
    raise RuntimeError(f"the pool does not have all of {names} whole")


def refused(ours, limit=90):
    """The server comes up with nothing of what the storage server and aftersync had there: virtax stops the machine. Says why."""
    began = host("date '+%F %T'"); host(f"rm -rf {STORE}/* {HOME}/*")
    if ours.on: ours.mend()
    must(f"systemctl start {UNITS}")
    for _ in range(limit * 2):
        said = host(f"journalctl -u virtax-worker --since '{began}' --no-pager -o cat | grep -m1 'the machine is stopped: the storage server does not serve'")
        if said: return re.sub(r"\x1b\[[0-9;]*m", "", said)
        time.sleep(.5)
    raise RuntimeError("virtax did not refuse the disk")


def go_on(ours):
    """What a server's owner does who knows that the pool lacks nothing that counts."""
    must("systemctl stop virtax-worker virtax-storage"); host(f"rm -rf {STORE}/*"); must(f"mkdir {STORE}/layers")
    if ours.on: ours.mend()
    must("systemctl start virtax-storage virtax-worker")
    for _ in range(60):
        said = vx("machine", "start", M, js=False, check=False)
        if not said.returncode: return
        time.sleep(1)
    raise RuntimeError(f"the machine does not start: {said.stderr.decode()[-400:]}")


def once_more(ours, path):
    """Reads all of the disk, writes more, and dies again. What the clients were told of before is still there, and now as well."""
    read = ex(M, "sh", "-c", "cat /dev/vda | wc -c", timeout=300).strip()
    ours.start(); reached(); clients = Load(f"{path}2"); time.sleep(1)
    ex(M, "sh", "-c", "dd if=/dev/urandom of=/var/lib/postgresql/more bs=1M count=200 2>/dev/null && sync"); began = time.time()
    while True:
        time.sleep(1)
        try: clients.all_answered(); break
        except RuntimeError:
            if time.time() - began > 60: raise
    die("power", ours); clients.stop(); print("again:", read, "bytes read;", come_back("power", ours)); ready()
    first, second = after(path), after(f"{path}2")
    return dict(told=first["told"] + second["told"], gone=first["gone"] + second["gone"], sound=sound())


def one(kind, on, k):
    fresh(); reached(); ours, path = Ours(on), f"/tmp/{kind}{int(on)}{k}.tsv"
    clients = Load(path); time.sleep(3 + k * .37)
    if kind == "copy": vx("machine", "capture", M, "--name", f"p{int(on)}{k}")
    if kind == "alone": ours.kill(); time.sleep(1)
    clients.all_answered()
    if kind == "silent": subprocess.Popen(["bash", "prove/far.sh", "14000"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(3)
    if kind == "quiet": clients.stop(); all_in_the_pool()
    copies, frozen = [], {}
    if kind in ("stuck", "whole"):
        subprocess.Popen(["bash", "prove/far.sh", "14000" if kind == "stuck" else "stop"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(1.5)
        for c in "ab":
            copies.append(subprocess.Popen(["vx", "disk", "copy", BOOT, "--name", f"{c}{int(on)}{k}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            if kind == "whole" and c == "b": frozen = killed_at_the_note(ours)
            time.sleep(2)
            if c == "a": subprocess.Popen(["vx", "machine", "exec", M, "--no-terminal", "--", "sh", "-c", "dd if=/dev/urandom of=/var/lib/postgresql/more bs=1M count=150 conv=fsync"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(2)
        print("copies asked for:", [c.poll() for c in copies], storage_said("frozen|sealed|new layer"), open(f"{HOME}/open.json").read() if on else "")
    if kind == "whole":
        must("bash prove/far.sh go"); [c.wait() for c in copies]; whole_there(set(frozen)); print("whole in the pool, and noted here:", frozen)
    if kind == "off":
        if on: ours.kill(); must(f"{OURS} off")
        time.sleep(4)
    left, gates, how = behind(), ours.gates() if kind not in ("quiet", "whole") else "", "gone" if kind in ("gone", "silent", "alone", "store") else "power"
    die(how, ours); clients.stop(); [c.kill() for c in copies]
    if kind in ("silent", "stuck"): pool(os.environ["FAR"])
    if kind == "store": mended = refused(ours); go_on(ours)
    else: mended = come_back(how, ours, frozen)
    back = ready()
    r = after(path) | dict(back_s=back, sound=sound(), behind_kib=left)
    print(kind, WITH if on else PLAIN, k, r, "\n ", gates, "\n ", mended, "\n ", storage_said("read back from|not served|sealed"), flush=True)
    if kind == "whole": r |= once_more(ours, path)
    copies or roomy(); return r


good, found = True, {}
try:
    one_disk(); time.sleep(8); pool(os.environ.get("FAR") or 0)     # only now: what the image took to upload is over
    for kind, times in ROUNDS:
        for k, on in by_turns(int(times)):
            if kind in ("alone", "whole") and not on: continue
            side = WITH if on else PLAIN; r = one(kind, on, k); found.setdefault((kind, side), []).append(r)
            for what, name in KEPT.items(): rec(f"{kind}, {side}: {name}", [x[what] for x in found[kind, side]])
            if on and kind != "off": good &= r["gone"] == 0 and r["sound"] == "yes"
except Exception as e: went_wrong(e)
print(host("tail -n 25 /tmp/aftersync.log")); end(good)

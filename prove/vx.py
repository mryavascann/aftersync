"""A thin way to call vx, and the results of an experiment, which are on the disk as soon as they are known."""
import json, os, statistics as st, subprocess, sys, time


def vx(*words, inp=None, check=True, js=True, timeout=60):
    command = ["vx", *map(str, words)]
    if js:
        at = command.index("--") if "--" in command else len(command)
        command[at:at] = ["--json"]
    r = subprocess.run(command, input=inp, capture_output=True, timeout=timeout)
    if check and r.returncode:
        raise RuntimeError(f"{' '.join(command)} -> {r.returncode}: {r.stderr.decode()[-600:]}")
    if not js:
        return r
    out = r.stdout.decode()
    return json.loads(out) if out.strip() else {}


def ex(m, *words, inp=None, check=True, timeout=120):
    """Runs a command in a machine. It goes past the machine's network, and past its gate."""
    command = ["vx", "machine", "exec", m, "--no-terminal"] + (["--input"] if inp is not None else []) + ["--", *map(str, words)]
    try:
        r = subprocess.run(command, input=inp, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as e:
        print(f"exec {words} hangs after {len(e.stdout or b'')} bytes: {(e.stdout or b'')[-80:]} {(e.stderr or b'')[-300:]}", flush=True)
        raise
    if check and r.returncode:
        raise RuntimeError(f"exec {words} -> {r.returncode}: {r.stderr.decode()[-600:]}")
    return r.stdout.decode()


def boot(image, name=None):
    disk = vx("disk", "from-image", image, "--name", name or image.split("/")[-1])["id"]
    vx("disk", "wait", disk, js=False, timeout=400)
    return disk


def flushes(m):
    """How often the machine has flushed its disk since it started, by its own kernel's count."""
    return int(ex(m, "cat", "/sys/block/vda/stat").split()[15])


def _said(command):
    r = subprocess.run(command, shell=True, capture_output=True, text=True)
    return r.stdout.strip() or None


# Every experiment is given the file for its results first.
PATH = sys.argv[1] if sys.argv[1:] and sys.argv[1].endswith(".json") else None
ABOUT = dict(
    commit=_said("git -c safe.directory='*' rev-parse --short HEAD"),
    virtax=_said("grep -hm1 ^version /home/${SUDO_USER:-nobody}/one/cluster.toml | cut -d'\"' -f2"),
    server=dict(cores=os.cpu_count(), memory_gib=round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30) if hasattr(os, "sysconf") else None),
    run=os.environ.get("GITHUB_RUN_ID"), asked=sys.argv[2:], began=time.strftime("%F %T", time.gmtime()), ended=False)
RES = dict(about=ABOUT)


def _keep():
    if PATH:
        with open(PATH, "w") as f:
            json.dump(RES, f, indent=1)


def rec(name, value):
    RES[name] = value
    print(f"  {name}: {value}", flush=True)
    _keep()


def end(good=True):
    """The experiment ran to its end. It is good when aftersync kept what it promises."""
    ABOUT["ended"], ABOUT["good"] = "FAILED" not in RES, bool(good)
    _keep()
    sys.exit(0 if good and "FAILED" not in RES else 1)


def spread(xs, digits=1):
    xs = sorted(xs)
    return dict(median=round(st.median(xs), digits), p90=round(xs[int(len(xs) * .9)], digits), worst=round(xs[-1], digits), n=len(xs))

"""A thin way to call vx and time it. Every number is what a caller waits, vx's own start included."""
import json, os, subprocess, sys, time, statistics as st, concurrent.futures as cf

def vx(*a, inp=None, check=True, js=True, timeout=60):
    cmd = ["vx", *map(str, a)]
    if js:
        i = cmd.index("--") if "--" in cmd else len(cmd)
        cmd[i:i] = ["--json"]
    r = subprocess.run(cmd, input=inp, capture_output=True, timeout=timeout)
    if check and r.returncode:
        raise RuntimeError(f"{' '.join(cmd)} -> {r.returncode}: {r.stderr.decode()[-600:]}")
    if not js:
        return r
    out = r.stdout.decode()
    return json.loads(out) if out.strip() else {}

def ex(m, *cmd, inp=None, check=True, timeout=120):
    a = ["vx", "machine", "exec", m, "--no-terminal"] + (["--input"] if inp is not None else []) + ["--", *map(str, cmd)]
    try: r = subprocess.run(a, input=inp, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as e:     # what had it said by then?
        print(f"exec {cmd} hangs after {len(e.stdout or b'')} bytes, {len(e.stderr or b'')} of errors: {(e.stdout or b'')[-80:]} {(e.stderr or b'')[-300:]}", flush=True); raise
    if check and r.returncode:
        raise RuntimeError(f"exec {cmd} -> {r.returncode}: {r.stderr.decode()[-600:]}")
    return r.stdout.decode()

def sh(m, script, **k):
    return ex(m, "sh", "-c", script, **k)

class T:
    def __enter__(s): s.t = time.perf_counter(); return s
    def __exit__(s, *a): s.ms = (time.perf_counter() - s.t) * 1000

def med(xs): return round(st.median(xs), 1)
def rng(xs): return f"{med(xs)} ms (min {min(xs):.1f}, max {max(xs):.1f}, n={len(xs)})"

RES = {}
def rec(name, value):
    RES[name] = value
    print(f"  {name}: {value}", flush=True)

def save(path):
    with open(path, "w") as f: json.dump(RES, f, indent=1)

def boot(image, name=None):
    d = vx("disk", "from-image", image, "--name", name or image.split("/")[-1])["id"]
    vx("disk", "wait", d, js=False, timeout=400)
    return d

def copy(d): return vx("disk", "copy", d)["id"]

def point_boot(p):
    return next(x["disk"] for x in vx("point", "get", p)["disks"] if x["name"] == "boot")

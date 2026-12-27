"""aftersync does two things about a row that is gone: it holds replies until the pool has what they stand on, and after a power cut
it sets local copies aside that may be shorter than the pool's. What does each of them keep without the other? The second is for a
virtax before 0.1.21: a newer one finds out itself which copy it may read, aftersync leaves the copies to it, and sides that differ in that do not.

parts.py OUT N [MS...]    every death N times with each: neither, the replies held only, the copies set aside only, both. Then, with
                          both, how long eight clients wait for a pool whose synced writes take so much longer
The deaths: silent   the disk is lost, when the pool had not answered for 3 s
            copy     the power goes right after a copy of the machine was taken"""
import ctypes, os, platform, struct, subprocess, sys, time

from logs import behind
from node import *
from pg import *
from vx import end, rec, spread, vx

TIMES, FARS, FAR = int(sys.argv[2]), sys.argv[3:], os.environ["FAR"]
HELD, ASIDE = "replies held, nothing set aside", "copies set aside, replies not held"
SIDES = [PLAIN, HELD, ASIDE, WITH]


def bpf(command, attributes):
    libc = ctypes.CDLL(None, use_errno=True); room = ctypes.create_string_buffer(attributes.ljust(128, b"\0"), 128)
    got = libc.syscall(dict(x86_64=321, aarch64=280)[platform.machine()], command, room, 128)
    if got < 0: raise OSError(ctypes.get_errno(), f"bpf {command}")
    return got


def let_all_go():
    """Every gate stands and lets everything go, as `aftersync off` has it for a moment: the flag `open` of the one entry of `hosts`."""
    path, key, value = ctypes.create_string_buffer(b"/sys/fs/bpf/aftersync/maps/hosts"), ctypes.create_string_buffer(4), ctypes.create_string_buffer(64)
    fd = bpf(7, struct.pack("Q", ctypes.addressof(path)))
    entry = struct.pack("IIQQQ", fd, 0, ctypes.addressof(key), ctypes.addressof(value), 0)
    bpf(1, entry); value[36:40] = struct.pack("I", 1); bpf(2, entry); os.close(fd)


def one(kind, side, k):
    fresh(); reached(); ours, path = Ours(side != PLAIN), f"/tmp/{kind}{SIDES.index(side)}{k}.tsv"
    if side == ASIDE: let_all_go()
    clients = Load(path); time.sleep(3 + k * .37); clients.all_answered()
    if kind == "copy": vx("machine", "capture", M, "--name", f"p{SIDES.index(side)}{k}"); clients.all_answered()
    if kind == "silent": subprocess.Popen(["bash", "prove/far.sh", "14000"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(3)
    left, how = behind(), "gone" if kind == "silent" else "power"
    die(how, ours); clients.stop()
    if kind == "silent": pool(FAR)
    if side == HELD: ours.on = False       # what may be short stays where it is
    mended = come_back(how, ours); ready(); r = after(path) | dict(sound=sound(), behind_kib=left)
    print(kind, side, k, r, "\n ", mended, "\n ", storage_said("read back from|not served|set aside"), flush=True); roomy(); return r


good, found = True, {}
try:
    one_disk(); time.sleep(8); pool(FAR)
    ours = Ours(True); let_all_go(); ours.reboot()      # it can be done here
    for kind in ("silent", "copy"):
        for k in range(TIMES):
            for side in SIDES if k % 2 == 0 else SIDES[::-1]:
                r = one(kind, side, k); found.setdefault((kind, side), []).append(r); good &= side != WITH or r["gone"] == 0 and r["sound"] == "yes"
                for what in ("told", "gone", "sound", "behind_kib"): rec(f"each part, {kind}, {side}: {what}", [x[what] for x in found[kind, side]])
    for far in FARS:
        pool(far); ours = Ours(True); fresh(); reached(); clients = Load(f"/tmp/far{far}.tsv"); time.sleep(12); clients.all_answered(); clients.stop(); ours.reboot()
        took = sorted(t * 1e3 for *_, t in told(f"/tmp/far{far}.tsv"))
        rec(f"a synced write takes {ABOUT['a_synced_write_to_the_pool_ms']} ms", dict(waited={f"p{p}": round(took[len(took) * p // 100], 1) for p in (5, 10, 25, 50, 75, 90, 95)}, n=len(took)))
except Exception as e: went_wrong(e)
print(host("tail -n 25 /tmp/aftersync.log")); end(good)

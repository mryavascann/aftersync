"""Shows on a screen how the server stands, three times a second: whether virtax's storage server runs, what the pool lacks, and what
aftersync says of its gates. Everything is asked anew each time."""
import subprocess, time

from logs import behind

DIM, AMBER, RED, BOLD, OFF = "\x1b[38;5;246m", "\x1b[38;5;214m", "\x1b[38;5;203m", "\x1b[1m", "\x1b[0m"


def host(command): return subprocess.run(command, shell=True, capture_output=True, text=True).stdout.strip()


def lacks():
    try: return f"{behind() / 1024:,.1f} MiB"
    except OSError: return "?"


print("\x1b[?25l\x1b[2J", end="")
while True:
    runs, late = host("systemctl is-active virtax-storage"), int((host("dmsetup table far").split() or ["0"])[-1])
    gates = [line for line in host("aftersync status 2>/dev/null || target/release/aftersync status").splitlines() if line.startswith(("TAP", "virtax-x"))]
    gates = [DIM + "$ aftersync status" + OFF, *(line[:54] for line in gates)] if len(gates) > 1 else []
    lines = [f"{'virtax-storage':<34}" + (BOLD if runs == "active" else RED) + runs + OFF,
             f"{'the pool answers a write after':<34}" + (AMBER if late > 1000 else BOLD) + (f"{late:,} ms" if late else "no added delay") + OFF,
             f"{'written, and not in the pool yet':<34}" + BOLD + lacks() + OFF, *gates]
    print("\x1b[H" + "".join(line + "\x1b[K\n" for line in lines) + "\x1b[J", end="", flush=True); time.sleep(.3)

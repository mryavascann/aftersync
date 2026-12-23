"""Shows on a screen what the eight clients outside the server have been told, ten times a second, with the time of day.
watch.py FILE [FILE...]: files that prove/clients.py writes. The one that was written to last is shown."""
import os, sys, time

DIM, AMBER, BOLD, OFF = "\x1b[38;5;246m", "\x1b[38;5;214m", "\x1b[1m", "\x1b[0m"
GLYPHS = dict(zip("0123456789,", (
    "█████ █   █ █   █ █   █ █████", "  █    ██     █     █   █████", "█████     █ █████ █     █████", "█████     █ █████     █ █████", "█   █ █   █ █████     █     █",
    "█████ █     █████     █ █████", "█████ █     █████ █   █ █████", "█████     █    █    █     █  ", "█████ █   █ █████ █   █ █████", "█████ █   █ █████     █ █████", "               █   █ ")))
GLYPHS = {c: [g[i:i + 5].ljust(5) for i in range(0, 30, 6)] for c, g in GLYPHS.items()} | {",": ["  ", "  ", "  ", " █", "█ "]}


def large(number): return [" ".join(GLYPHS[c][row] for c in f"{number:,}") for row in range(5)]


class Told:
    """What the clients wrote down so far: for each of them how many rows, and when it had its last reply."""

    def __init__(self, path): self.path, self.f, self.rest, self.of = path, open(path), "", {}

    def read(self):
        if os.path.getsize(self.path) < self.f.tell(): self.__init__(self.path)     # it was begun anew
        *lines, self.rest = (self.rest + self.f.read()).split("\n")
        for line in lines:
            who, _, at, _ = line.split("\t"); self.of[int(who)] = (self.of.get(int(who), (0, 0))[0] + 1, float(at))
        return self.of


def picture(told, now, clock):
    lines = [clock, BOLD + "Eight clients, outside the server" + OFF, DIM + "Each adds a row, waits for the reply," + OFF, DIM + "and then adds the next." + OFF, ""]
    lines += [BOLD + row + OFF for row in large(sum(rows for rows, _ in told.values()))] + ["", "rows acknowledged", DIM + f"{'client':<10}{'rows':>10}{'last reply':>21}" + OFF]
    for i, who in enumerate(sorted(told), 1):
        rows, at = told[who]; ago = max(0, now - at)
        lines.append(f"{i:<10}{rows:>10,}" + (AMBER if ago > .5 else "") + f"{f'{ago:.1f} s ago':>21}" + OFF)
    return "\x1b[H" + "".join(line + "\x1b[K\n" for line in lines) + "\x1b[J"


if __name__ == "__main__":
    print("\x1b[?25l\x1b[2J", end=""); shown = None
    while True:
        there = [p for p in sys.argv[1:] if os.path.exists(p)]; last = max(there, key=os.path.getmtime, default=None)
        if last and (not shown or shown.path != last): shown = Told(last)
        at = time.time(); clock = time.strftime("%H:%M:%S", time.gmtime(at)) + f".{int(at * 10) % 10} UTC"
        print(picture(shown.read() if shown else {}, time.monotonic(), clock), end="", flush=True); time.sleep(.1)

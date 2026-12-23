"""Puts what the experiments found into the README, between its markers. Takes only runs that ended, in which aftersync kept its
promise, and that were all made of one state of this repository; and leaves no table without them.

readme.py NUMBERS: a directory with the results of every job, as the workflow leaves them. What `./prove.sh short` left is in
                   NUMBERS/short"""
import glob, json, os, re, subprocess, sys

PLAIN, WITH, WAITS, README = "plain virtax", "with aftersync", "every flush waits", "README.md"
found = {}
for path in sorted(glob.glob(f"{sys.argv[1]}/**/*.json", recursive=True)):
    with open(path) as f: found[path] = json.load(f)
if bad := [p for p, r in found.items() if not (r["about"]["ended"] and r["about"].get("good"))]: sys.exit(f"these did not end well: {bad}")
if len(made := {(r["about"]["commit"], r["about"]["virtax"]) for r in found.values()}) != 1: sys.exit(f"these are not of one state: {made}")
short = [p for p in found if os.path.basename(os.path.dirname(p)) == "short"]
NEAR, FAR = "near", "far"


def each(pattern):
    """Every result with such a name: where its pool was, what the name says, and its value."""
    for path, r in found.items():
        for name, value in r.items():
            if path not in short and (m := re.fullmatch(pattern, name)): yield NEAR if r["about"]["a_synced_write_to_the_pool_ms"] < 2 else FAR, m.groups(), value


def table(rows): return "\n".join("| " + " | ".join(map(str, r)) + " |" for r in rows)


def middle(xs): return sorted(xs)[len(xs) // 2]


# How the server died, and what the results call it. The first of them are in the table, the others below it.
LOST, WHOLE = "(told|told and gone|the table and its index are whole)", "the table and its index are whole"
DEATHS = {"gone": "Disk lost: only the pool is left", "power": "Power cut", "copy": "Power cut, just after the disk was copied", "quiet": "Power cut, when the pool had had everything for a second",
          "alone": "Disk lost, with aftersync's own program killed before", "stuck": "Power cut, when the pool had not answered for 6 s and the disk was copied twice meanwhile",
          "redis": "Disk lost, with Redis (`appendfsync always`) in place of Postgres"}
MORE = {"a database on two disks": "Disk lost, with the database on two disks", "the pool silent for 8 s, then the server gone": "Disk lost, when the pool had not answered for 8 s",
        "whole": "Two power cuts. The disk is copied twice while the pool does not answer, aftersync's program is killed before the pool has the copied layers, and the power goes. Then all of the disk is read, more is written, and the power goes again",
        "gitea": "Disk lost, with Gitea: issues in place of rows. It writes too slowly for the pool to fall behind"}


def deaths(names):
    cell = {}
    for pool, (kind, side, what), value in each(rf"(\w+), ({PLAIN}|{WITH}): {LOST}"): cell.setdefault((kind, pool, side), {}).setdefault(what, []).extend(value)
    for pool, (kind, side), v in each(rf"(a database on two disks|the pool silent for 8 s, then the server gone), ({PLAIN}|{WITH})"):
        for what, key in (("told", "told"), ("told and gone", "gone"), (WHOLE, "sound")): cell.setdefault((kind, pool, side), {}).setdefault(what, []).extend(v[key])
    cell = {k: c for k, c in cell.items() if k[0] in names}
    # The database itself has to be whole, whatever is gone from it.
    if broken := {k: c[WHOLE] for k, c in cell.items() if any(x != "yes" for x in c.get(WHOLE, []))}: sys.exit(f"say in the README that an index was broken: {broken}")
    if short_of := [k for k, c in cell.items() if k[2] == WITH and sum(c["told and gone"])]: sys.exit(f"rows are gone with aftersync: {short_of}")

    def said(kind, pool, side):
        c = cell.get((kind, pool, side)); return f"**{sum(c['told and gone']):,}** of {sum(c['told']):,}" if c else "–"
    return [(says, *[said(kind, pool, side) for pool in (NEAR, FAR) for side in (PLAIN, WITH)], times(cell, kind)) for kind, says in names.items() if any(k[0] == kind for k in cell)]


def times(cell, kind):
    """In how many deaths, for each side, near and far."""
    counts = [max(len(cell.get((kind, pool, side), {}).get("told", [])) for side in (PLAIN, WITH)) for pool in (NEAR, FAR)]
    return " + ".join(str(n) for n in counts if n)


def cuts(): return table(deaths(DEATHS))
def more(): return table(deaths(MORE))


def rates():
    """What a client waits for a row, and how many rows all of them are told of."""
    cell = {}
    for pool, (kind, side, what), v in each(rf"(gone|power|copy), ({PLAIN}|{WITH}): (rows a second|a client waits, ms)"): cell.setdefault((what, pool, side), []).extend(v)
    if not cell: return ""
    return table([(says, *[f"{middle(cell[what, pool, side]):,.{digits}f}{unit}" for pool in (NEAR, FAR) for side in (PLAIN, WITH)])
                  for what, says, digits, unit in (("a client waits, ms", "A client waits for its reply, median", 1, " ms"), ("rows a second", "Rows a second, all eight clients", 0, ""))])


def order():
    """Later records that are there while earlier ones are not: one number for each death."""
    how, cell = dict(gone="Disk lost", power="Power cut"), {}
    for pool, (kind, side, ms), rounds in each(rf"(\w+), ({PLAIN}|{WITH}), (\d+) ms after the new layer began"): cell.setdefault((pool != NEAR, kind, int(ms)), {}).setdefault(side, []).extend(r["later_without_earlier"] for r in rounds if r["counts"])
    shown = lambda xs: " and ".join(f"{x:,}" for x in xs)
    return table([(f"{how[kind]} {ms} ms after a copy", "10 ms away" if far else "beside the server", shown(c.get(PLAIN, [])), shown(c.get(WITH, []))) for (far, kind, ms), c in sorted(cell.items())])


def gap():
    """One of those deaths, record by record: the one with the most of them missing before later ones."""
    all_ = [r["stretches"] for _, _, rounds in each(rf"(\w+), {PLAIN}, (\d+) ms after the new layer began") for r in rounds if r["counts"] and len(r["stretches"]) == 2]
    if not all_: return ""
    (a, b), (c, d) = max(all_, key=lambda s: s[1][0] - s[0][1])
    return f"In one of these deaths records {a:,} to {b:,} and {c:,} to {d:,} came back, and nothing in between."


def cost():
    """The median of each of two turns, from the smaller to the larger."""
    says, cell, flushes = dict(postgres="A row in Postgres, eight clients at once", gitea="A new issue in Gitea", nextcloud="A small upload to Nextcloud"), {}, {}
    for pool, (app, side), v in each(rf"(postgres|gitea|nextcloud), ({PLAIN}|{WITH}|{WAITS}), ms, \d"): cell.setdefault((app, pool, side), []).append(v["median"]); flushes.setdefault(app, []).append(v["flushes_each"])

    def said(xs):
        if not xs: return "–"
        a, b = (f"{x:.1f}" if x < 9.95 else f"{x:,.0f}" for x in (min(xs), max(xs))); return a if a == b else f"{a} to {b}"
    return table([(what, f"{max(1, middle(flushes[app])):.0f}", *[said(cell.get((app, pool, side))) for pool in (NEAR, FAR) for side in (PLAIN, WITH, WAITS)]) for app, what in says.items() if app in flushes])


def stream():
    a, b = ({side: v for _, (side,), v in each(rf"({PLAIN}|{WITH}), {what}, MB a second")} for what in ("nothing written", "while it writes 16 KiB and flushes, again and again"))
    if not a: return ""
    often = next(v for _, _, v in each("flushes a second meanwhile"))[WITH]
    return (f"A download from a machine runs at {a[WITH]['median']:.0f} MB/s with aftersync and {a[PLAIN]['median']:.0f} without. "
            f"While the machine also writes and flushes, {min(often)} to {max(often)} times a second, it is {b[WITH]['median']:.0f} MB/s with aftersync and {b[PLAIN]['median']:.0f} without.")


def proof():
    return "```text\n" + subprocess.run([sys.executable, "prove/table.py", *short], capture_output=True, text=True, check=True).stdout.rstrip() + "\n```" if short else ""


def server():
    has = {(r["about"]["server"]["cores"], r["about"]["server"]["memory_gib"], r["about"]["virtax"]) for r in found.values() if "server" in r["about"]}
    if len(has) != 1: print(f"not one kind of server: {has}"); return ""
    cores, memory, version = has.pop()
    return f"Every number on this page comes from `prove/`, run on GitHub's hosted runners ({cores} cores, {memory} GiB of memory, nested virtualisation) with virtax {version}. The raw results are in `prove/numbers/`."


with open(README, encoding="utf-8") as f: text = f.read()
for name, make in dict(cuts=cuts, more=more, rates=rates, order=order, proof=proof, cost=cost, stream=stream, server=server).items():
    body = make(); print(f"== {name}\n{body}\n")
    if not body and "partly" not in sys.argv: sys.exit(f"nothing was found for `{name}`")
    text, n = re.subn(rf"<!-- {name} -->\n(?:.*?<!-- /{name} -->\n)?", lambda m: f"<!-- {name} -->\n{body}\n<!-- /{name} -->\n", text, flags=re.S)
    if n != 1: sys.exit(f"the README has {n} places for `{name}`")
text, n = re.subn(r"In one of these deaths records .*? came back, and nothing in between\.", lambda m: gap() or m[0], text)
if n != 1: sys.exit(f"the README has {n} places for the death that is told record by record")
with open(README, "w", encoding="utf-8", newline="\n") as f: f.write(text)

"""Puts what the experiments found into the README's tables, between their markers. Takes only runs that ended, in which aftersync
kept its promise, and that were all made of one state of this repository; and leaves no table without them.

readme.py NUMBERS: a directory with the results of every job, as the workflow leaves them"""
import glob, json, os, re, subprocess, sys

PLAIN, WITH, README = "plain virtax", "with aftersync", "README.md"
found = {}
for path in sorted(glob.glob(f"{sys.argv[1]}/**/*.json", recursive=True)):
    with open(path) as f: found[path] = json.load(f)
bad = [p for p, r in found.items() if not (r["about"]["ended"] and r["about"].get("good"))]
if bad: sys.exit(f"these did not end well: {bad}")
if len(made := {(r["about"]["commit"], r["about"]["virtax"]) for r in found.values()}) != 1: sys.exit(f"these are not of one state: {made}")


short = [found.pop(p) and p for p in list(found) if os.path.basename(os.path.dirname(p)) == "short"]      # what `./prove.sh short` left


def table(*rows): return "\n".join("| " + " | ".join(map(str, r)) + " |" for r in rows)


def where(r):
    """How far the pool is, as measured: how long a synced write to it takes."""
    ms = r["about"]["a_synced_write_to_the_pool_ms"]; return "beside the server" if ms < 2 else f"{ms:.0f} ms away"


def each(pattern):
    """Every result with such a name: how far its pool was, what the name says, and its value."""
    for r in found.values():
        for name, value in r.items():
            if m := re.fullmatch(pattern, name): yield where(r), m.groups(), value


def lost(told, gone):
    """`told` rows in all, and how many of them were gone: in how many deaths, and at worst."""
    if not told: return ""
    if len(gone) == 1: return f"{told[0]:,}, then **{gone[0]:,}** (one death)"
    if not sum(gone): return f"{sum(told):,}, then **0** ({len(gone)} deaths)"
    return f"{sum(told):,}, then **{sum(gone):,}** (in {sum(g > 0 for g in gone)} of {len(gone)} deaths, {max(gone):,} at worst)"


def cuts():
    how = dict(gone="with its machines' disks; only the pool is left", power="the power goes", copy="the power goes, just after a copy of the machine was taken", quiet="the power goes, after a second in which the pool had all",
               alone="with its machines' disks, and aftersync's own program was dead before it")
    how["stuck"] = "the power goes, when its pool had not answered for 6 s and the machine's disk was copied twice meanwhile"
    how["whole"] = "the power goes, when the disk was copied twice while its pool did not answer, and aftersync's own program died before the pool had the copied layers; then all of the disk is read, and the power goes once more"
    how |= {"a database on two disks": "with its machines' disks; the database was on two of them", "the pool silent for 8 s, then the server gone": "with its machines' disks, when its pool had not answered for 8 s"}
    cell, broken = {}, {}
    for pool, (kind, side, what), value in each(r"(\w+), (plain virtax|with aftersync): (told|told and gone|the table and its index are whole)"):
        if kind not in how: continue
        cell.setdefault((pool, kind), {}).setdefault((side, what), []).extend(value)
    for pool, (name, side), v in each(r"(a database on two disks|the pool silent for 8 s, then the server gone), (plain virtax|with aftersync)"):
        c = cell.setdefault((pool, name), {})
        for what, key in (("told", "told"), ("told and gone", "gone"), ("the table and its index are whole", "sound")): c.setdefault((side, what), []).extend(v[key])
    rows = []
    for (pool, kind), c in sorted(cell.items(), key=lambda x: (x[0][0], list(how).index(x[0][1]))):
        plain, ours = [lost(c.get((side, "told"), []), c.get((side, "told and gone"), [])) for side in (PLAIN, WITH)]
        if hurt := sum(v != "yes" for v in c.get((PLAIN, "the table and its index are whole"), [])): plain += f"; index broken in {hurt}"
        rows.append((how[kind], pool, plain or "–", ours))
    return table(*rows)


def order():
    how, cell = dict(gone="with its machines' disks", power="the power goes"), {}
    for pool, (kind, side, ms), rounds in each(r"(\w+), (plain virtax|with aftersync), (\d+) ms after the new layer began"):
        cell.setdefault((pool, kind, int(ms)), {}).setdefault(side, []).extend(r["later_without_earlier"] for r in rounds if r["counts"])
    shown = lambda xs: ", ".join(f"{x:,}" for x in xs)
    return table(*[(f"{how[kind]}, {ms} ms after", pool, shown(c.get(PLAIN, [])), shown(c.get(WITH, []))) for (pool, kind, ms), c in sorted(cell.items())])


def gap():
    """One of those deaths, record by record: the one with the most of them missing before later ones."""
    deaths = [r["stretches"] for _, _, rounds in each(r"(\w+), plain virtax, (\d+) ms after the new layer began") for r in rounds if r["counts"] and len(r["stretches"]) == 2]
    if not deaths: return ""
    (a, b), (c, d) = max(deaths, key=lambda s: s[1][0] - s[0][1])
    return f"In one of these deaths records {a:,} to {b:,} and {c:,} to {d:,} came back, and nothing in between."


def proof():
    if not short: return ""
    return "```text\n" + subprocess.run([sys.executable, "prove/table.py", *short], capture_output=True, text=True, check=True).stdout.rstrip() + "\n```"


def programs():
    says, cell = dict(redis="Redis, `appendfsync always`: keys", gitea="Gitea: issues"), {}
    for pool, (app, side, what), value in each(r"(redis|gitea), (plain virtax|with aftersync): (told|told and gone)"): cell.setdefault((app, pool), {}).setdefault((side, what), []).extend(value)
    return table(*[(says[app], pool, *[lost(c.get((side, "told"), []), c.get((side, "told and gone"), [])) for side in (PLAIN, WITH)]) for (app, pool), c in sorted(cell.items(), reverse=True)])


def cost():
    says, cell = dict(nextcloud="A small upload to Nextcloud", gitea="A new issue in Gitea"), {}
    for pool, (app, side), v in each(r"(nextcloud|gitea), (plain virtax|with aftersync|every flush waits), ms, \d"):
        c = cell.setdefault((app, pool), {}); c.setdefault(side, []).append(f"{v['median']:.0f} ({v['p90']:.0f})"); c.setdefault("flushes", []).append(v["flushes_each"])
    return table(*[(f"{says[app]}: {sorted(c['flushes'])[len(c['flushes']) // 2]:.0f} flushes", pool, *[" / ".join(c.get(side, [])) for side in (PLAIN, WITH, "every flush waits")]) for (app, pool), c in sorted(cell.items(), key=lambda x: (x[0][1], x[0][0]))])


def rates():
    """What a client waits for a row, and how many it is told of."""
    cell = {}
    for pool, (kind, side, what), v in each(r"(gone|power|copy), (plain virtax|with aftersync): (rows a second|a client waits, ms)"): cell.setdefault((pool, side), {}).setdefault(what, []).extend(v)
    middle = lambda xs: sorted(xs)[len(xs) // 2]
    return table(*[(pool, side, f"{middle(c['a client waits, ms']):.1f} ms", f"{middle(c['rows a second']):,}") for (pool, side), c in sorted(cell.items(), key=lambda x: (x[0][0], x[0][1] == WITH))])


def stream():
    a, b = ({side: v for _, (side,), v in each(rf"(plain virtax|with aftersync), {what}, MB a second")} for what in ("nothing written", "while it writes 16 KiB and flushes, again and again"))
    if not a: return ""
    often = next(v for _, _, v in each("flushes a second meanwhile"))[WITH]
    return (f"A download from a machine runs at {a[WITH]['median']:.0f} MB/s ({a[PLAIN]['median']:.0f} without aftersync; slowest {a[WITH]['worst']} and {a[PLAIN]['worst']}). While the machine writes and flushes "
            f"{min(often)} to {max(often)} times a second, at {b[WITH]['median']:.0f} ({b[PLAIN]['median']:.0f}; slowest {b[WITH]['worst']} and {b[PLAIN]['worst']}).")


with open(README, encoding="utf-8") as f: text = f.read()
for name, make in dict(cuts=cuts, order=order, proof=proof, programs=programs, cost=cost, rates=rates, stream=stream).items():
    body = make(); print(f"== {name}\n{body}\n")
    if not body and "partly" not in sys.argv: sys.exit(f"nothing was found for `{name}`")
    text, n = re.subn(rf"<!-- {name} -->\n(?:.*?<!-- /{name} -->\n)?", lambda m: f"<!-- {name} -->\n{body}\n<!-- /{name} -->\n", text, flags=re.S)
    if n != 1: sys.exit(f"the README has {n} places for `{name}`")
text, n = re.subn(r"In one of these deaths records .*? came back, and nothing in between\.", lambda m: gap() or m[0], text)
if n != 1: sys.exit(f"the README has {n} places for the death told of record by record")
if "partly" not in sys.argv:
    with open(README, "w", encoding="utf-8", newline="\n") as f: f.write(text)

"""Puts what the experiments found into the README's tables, between their markers.

readme.py NUMBERS: a directory with one directory of results for each job that ran"""
import glob, json, re, statistics as st, sys

ROOT, README = sys.argv[1], "README.md"
found = {p.replace("\\", "/"): json.load(open(p)) for p in sorted(glob.glob(f"{ROOT}/**/*.json", recursive=True))}
bad = [p for p, r in found.items() if "FAILED" in r]
if bad: sys.exit(f"these did not end well: {bad}")
PLAIN, OURS = "plain virtax", "with aftersync"
far = lambda p: "far" in p


def table(*rows): return "\n".join("| " + " | ".join(map(str, r)) + " |" for r in rows)


def cuts():
    how = dict(gone="its disk is gone with it", power="the power goes", quiet="the power goes, when all had been in the pool for a second", copy="the power goes, just after a copy of the machine was taken")
    out = []
    for away in (False, True):
        for kind, says in how.items():
            cell = {}
            for side in (PLAIN, OURS):
                told, gone = [], []
                for p, r in found.items():
                    if far(p) == away and f"{kind}, {side}: told" in r: told += r[f"{kind}, {side}: told"]; gone += r[f"{kind}, {side}: told and gone"]
                cell[side] = f"{sum(told):,}, then **{sum(gone):,}** (in {sum(g > 0 for g in gone)} of {len(gone)} deaths, up to {max(gone):,})" if sum(gone) else f"{sum(told):,}, then **0** ({len(gone)} deaths)" if told else ""
            if any(cell.values()): out.append((says, "a write takes 10 ms" if away else "in the server", cell[PLAIN], cell[OURS]))
    return table(*out)


def order():
    cell = {}
    for p, r in found.items():
        for name, v in r.items():
            if m := re.fullmatch(r"(\w+), (.+), (\d+) ms after the copy began", name): cell.setdefault((far(p), int(m[3]), m[1]), {}).setdefault(m[2], []).append(v["later_without_earlier"])
    shown = lambda xs: ", ".join(f"{x:,}" for x in xs)
    return table(*[(f"{ms} ms{', pool far away' if away else ''}", shown(c.get(PLAIN, [])), shown(c.get(OURS, []))) for (away, ms, _), c in sorted(cell.items())])


def apps():
    rows, which = [("", "Pool", "Plain virtax: told, then gone", "With aftersync: told, then gone"), ("---",) * 4], dict(nextcloud="Nextcloud, files", gitea="Gitea, issues")
    for away in (False, True):
        for app, says in which.items():
            cell = []
            for side in (PLAIN, OURS):
                got = [r[f"{app}, the server and its disk gone, {side}"] for p, r in found.items() if far(p) == away and f"{app}, the server and its disk gone, {side}" in r]
                got = [g for g in got if not g.get("pool")]
                dead = sum("does_not_come_back" in g for g in got); told, gone = (sum(g.get(k, 0) for g in got) for k in ("told", "gone"))
                cell.append("does not come up again" if dead else f"{told}, then **{gone}**" if got else "")
            if any(cell): rows.append((says, "a write takes 10 ms" if away else "in the server", *cell))
    return table(*rows)


def cost():
    rows = [("Median, ms (two turns)", "Pool", "Plain virtax", "With aftersync", "Every flush waits for the pool"), ("---",) * 5]
    for away in (False, True):
        for app, says in dict(nextcloud="An upload to Nextcloud", gitea="A new issue in Gitea").items():
            cell = []
            for side in (PLAIN, OURS, "every flush waits"): cell.append(" / ".join(f"{r[k]['median_ms']:.0f}" for p, r in found.items() if far(p) == away for k in (f"{app}, {side}, 1", f"{app}, {side}, 2") if k in r))
            if any(cell): rows.append((says, "a write takes 10 ms" if away else "in the server", *cell))
    more = []
    for p, r in found.items():
        if f"{PLAIN}, nothing written" in r:
            a, b = [[r[f"{s}, {w}"]["median"] for s in (PLAIN, OURS)] for w in ("nothing written", "while it writes 16 KiB and flushes, 40 times a second")]
            more.append(f"A download from a machine runs at {a[1]:.0f} MB/s ({a[0]:.0f} without aftersync), and at {b[1]:.0f} ({b[0]:.0f}) while the machine writes and flushes 40 times a second.")
    return table(*rows) + "".join("\n\n" + m for m in more)


text = open(README, encoding="utf-8").read()
for name, made in dict(cuts=cuts, order=order, apps=apps, cost=cost).items():
    body = made(); print(f"== {name}\n{body}\n")
    if body: text, n = re.subn(rf"<!-- {name} -->\n(?:.*?<!-- /{name} -->\n)?", lambda m: f"<!-- {name} -->\n{body}\n<!-- /{name} -->\n", text, flags=re.S); assert n == 1, name
open(README, "w", encoding="utf-8", newline="\n").write(text)

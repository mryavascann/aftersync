"""Puts what the experiments found into the README, between its markers. Takes only runs that ended, in which aftersync kept its
promise, and that were all made with the same program and the same virtax, but for the hole that virtax has closed; and leaves no
table without them.

readme.py NUMBERS: a directory with the results of every job, as the workflow leaves them. What `./prove.sh short` left is in
                   NUMBERS/short"""
import glob, json, os, re, subprocess, sys

PLAIN, WITH, WAITS, README = "plain virtax", "with aftersync", "every flush waits", "README.md"


def load(directory):
    results = {}
    for path in sorted(glob.glob(f"{directory}/**/*.json", recursive=True)):
        with open(path) as f: results[path] = json.load(f)
    return results


found = load(sys.argv[1])
if bad := [p for p, r in found.items() if not (r["about"]["ended"] and r["about"].get("good"))]: sys.exit(f"these did not end well: {bad}")
PRODUCT = ("src", "build.rs", "Cargo.toml", "Cargo.lock", "install", "install.sh")


def product(commit): return subprocess.run(["git", "rev-parse", *[f"{commit}:{part}" for part in PRODUCT]], capture_output=True, text=True, check=True).stdout


def job(path): return os.path.basename(os.path.dirname(path))


OLDER = ("parts",)      # made with the last virtax that had the hole
programs, virtax = {product(r["about"]["commit"]) for r in found.values()}, {r["about"]["virtax"] for p, r in found.items() if job(p) not in OLDER}
if len(programs) != 1 or len(virtax) != 1: sys.exit(f"these are not of one state: { {p: (r['about']['commit'], r['about']['virtax']) for p, r in found.items()} }")
short = [p for p in found if job(p) == "short"]
NEAR, FAR = "near", "far"


def each(pattern):
    """Every result with such a name: where its pool was, what the name says, and its value."""
    for path, r in found.items():
        for name, value in r.items():
            if path not in short and (m := re.fullmatch(pattern, name)): yield NEAR if r["about"]["a_synced_write_to_the_pool_ms"] < 2 else FAR, m.groups(), value


def table(rows): return "\n".join("| " + " | ".join(map(str, r)) + " |" for r in rows)


def middle(xs): return sorted(xs)[len(xs) // 2]


# How the server died, and what the results call it; and where the pool was in the deaths that the first table has. The others are below it.
LOST, WHOLE = "(told|told and gone|the table and its index are whole)", "the table and its index are whole"
DEATHS = {"gone": "Disk lost", "store": "All of the storage server's directory lost, and virtax then told to go on from the pool", "silent": "Disk lost, when the pool had not answered for 3 s", "power": "Power cut", "copy": "Power cut, right after the machine was captured", "quiet": "Power cut, one second after the pool had everything",
          "alone": "Disk lost, with aftersync's own program killed before", "a database on two disks": "Disk lost, with the database on two disks", "the pool silent for 8 s, then the server gone": "Disk lost, when the pool had not answered for 8 s",
          "stuck": "Power cut, when the pool had not answered for 7 s and the disk was copied twice meanwhile",
          "whole": "Two power cuts: before the first the disk is copied twice, the pool does not answer and aftersync's program is killed; after it all of the disk is read and more is written", "redis": "Disk lost, with Redis (`appendfsync always`) in place of Postgres", "gitea": "Disk lost, with Gitea in place of Postgres, and issues in place of rows"}
TWICE = ("whole",)      # in each of these rounds the server dies two times
FIRST = [("gone", FAR), ("silent", FAR), ("power", FAR), ("copy", FAR)]
AWAY = {NEAR: "beside the server", FAR: "10 ms away"}


def deaths():
    """For each way to die, place of the pool and side: what every death left."""
    cell = {}
    for pool, (kind, side, what), value in each(rf"(\w+), ({PLAIN}|{WITH}): {LOST}"): cell.setdefault((kind, pool, side), {}).setdefault(what, []).extend(value)
    for pool, (kind, side), v in each(rf"(a database on two disks|the pool silent for 8 s, then the server gone), ({PLAIN}|{WITH})"):
        for what, key in (("told", "told"), ("told and gone", "gone"), (WHOLE, "sound")): cell.setdefault((kind, pool, side), {}).setdefault(what, []).extend(v[key])
    cell = {k: c for k, c in cell.items() if k[0] in DEATHS}
    # The database itself has to be whole, whatever is gone from it.
    if broken := {k: c[WHOLE] for k, c in cell.items() if any(x != "yes" for x in c.get(WHOLE, []))}: sys.exit(f"say in the README that an index was broken: {broken}")
    if short_of := [k for k, c in cell.items() if k[2] == WITH and sum(c["told and gone"])]: sys.exit(f"rows are gone with aftersync: {short_of}")
    return cell


def lost(cells):
    found, rows = deaths(), []
    for kind, pool in cells:
        a, b = (found.get((kind, pool, side)) for side in (PLAIN, WITH))
        if a or b: rows.append((DEATHS[kind], AWAY[pool], *["not run" if not c else f"**{sum(c['told and gone']):,}** of {sum(c['told']):,}" for c in (a, b)], f"{max(len(c['told']) for c in (a, b) if c)}{' × 2' if kind in TWICE else ''}"))
    return table(rows)


def picture():
    """The death that the picture shows, recorded for the video."""
    for path, r in found.items():
        if PLAIN in r and "rows" in r[PLAIN]:
            a, b = r[PLAIN], r[WITH]
            for side in (b, a):      # counted here from the rows, whatever the record says of itself
                told, gone = len(side["rows"]), sum(not row[3] for row in side["rows"])
                if side is b and gone: sys.exit(f"rows are gone with aftersync: {gone} in {path}")
                if (told, gone) != (side["told"], side["gone"]): sys.exit(f"{path} has {told} rows with {gone} of them gone, and says {side['told']} and {side['gone']}")
            return (f"One death on each side: the pool, {r['about']['a_synced_write_to_the_pool_ms']:.0f} ms away, stops answering, and {a['died_s'] - a['silenced_s']:.0f} s later the server dies, and its own copy of the disk with it. Plain virtax went on acknowledging rows and lost {a['gone']:,} of {a['told']:,}. "
                    f"With aftersync the clients waited, and none of {b['told']:,} was lost, although aftersync's own program had been killed {b['died_s'] - b['killed_s']:.1f} s before ([every row](prove/{'/'.join(path.replace(os.sep, '/').split('/')[-3:])})).")
    return ""


def cuts(): return lost(FIRST)
def more(): return lost([(kind, pool) for kind in DEATHS for pool in (FAR, NEAR) if (kind, pool) not in FIRST])


def total():
    ours = [(2 if kind in TWICE else 1, c["told"]) for (kind, _, side), c in deaths().items() if side == WITH]
    return f"In this table and the folded one below, the server died {sum(times * len(told) for times, told in ours)} times with aftersync, with {sum(sum(told) for _, told in ours):,} acknowledged rows, keys and issues. None was lost."


def price():
    """Both ends of what it costs with a pool that is far away: one flush for a reply, and many."""
    waits, upload = {}, {}
    for pool, (side,), v in each(rf"(?:gone|power|copy), ({PLAIN}|{WITH}): a client waits, ms"):
        if pool == FAR: waits.setdefault(side, []).extend(v)
    for pool, (side,), v in each(rf"nextcloud, ({PLAIN}|{WITH}|{WAITS}), ms, \d"):
        if pool == FAR: upload.setdefault(side, []).append(v)
    if not waits or not upload: return ""
    ms = {side: sum(v["median"] for v in vs) / len(vs) for side, vs in upload.items()}
    return (f"The price is latency, and it depends on the pool. With one 10 ms away, a client of the Postgres below waits {middle(waits[WITH]):.0f} ms for a row instead of {middle(waits[PLAIN]):.0f}. "
            f"An upload to Nextcloud, with {middle([v['flushes_each'] for vs in upload.values() for v in vs]):.0f} flushes, takes {ms[WITH]:,.0f} ms instead of {ms[PLAIN]:,.0f}, and from {min(t['upload'][2] for t in times()):,.0f} to {max(t['upload'][2] for t in times()):,.0f} if every flush waits ([more of this](#what-it-costs), [and how it varied](#the-same-runs-three-times)).")


def rates():
    """What a client waits for a row, and how many rows all of them have in."""
    cell = {}
    for pool, (kind, side, what), v in each(rf"(gone|power|copy), ({PLAIN}|{WITH}): (rows a second|a client waits, ms)"): cell.setdefault((what, pool, side), []).extend(v)
    if not cell: return ""
    return table([(AWAY[pool], says, *[f"{middle(cell[what, pool, side]):,.{digits}f}{unit}" for side in (PLAIN, WITH)])
                  for pool in (NEAR, FAR) for what, says, digits, unit in (("a client waits, ms", "A client waits, median", 1, " ms"), ("rows a second", "Rows a second, all eight", 0, ""))])


def parts():
    """What each of the two parts keeps without the other, on a virtax that still had the hole."""
    for path, r in found.items():
        if job(path) == "parts" and f"With virtax {r['about']['virtax']} and the pool" not in text: sys.exit(f"the README names another virtax for `parts` than {r['about']['virtax']}")
    cell = {(kind, side, what): v for _, (kind, side, what), v in each(r"each part, (silent|copy), (.+): (told|gone)")}
    sides = (PLAIN, "replies held, nothing set aside", "copies set aside, replies not held", WITH)
    return table([(DEATHS[kind], *[f"**{sum(cell[kind, side, 'gone']):,}** of {sum(cell[kind, side, 'told']):,}" for side in sides]) for kind in ("silent", "copy") if (kind, PLAIN, "told") in cell])


def missing():
    """The workflow's experiments without a result. What became of one is for the README to say, and not to be passed over."""
    with open(".github/workflows/prove.yml") as f: jobs = re.findall(r"- \{ name: ([\w-]+)", f.read())
    return sorted(set(jobs) - {job(p) for p in found})


def order():
    """Later records that are there while earlier ones are not: one number for each death."""
    how, cell = dict(gone="Disk lost", power="Power cut"), {}
    for pool, (kind, side, ms), rounds in each(rf"(\w+), ({PLAIN}|{WITH}), (\d+) ms after the new layer began"): cell.setdefault((pool != NEAR, kind, int(ms)), {}).setdefault(side, []).extend(r["later_without_earlier"] for r in rounds if r["counts"])
    for path, r in found.items():
        if job(path).startswith("order") and f"at most {r['about'].get('the_pool_takes_mb_a_second')} MB a second" not in text: sys.exit(f"the README says something else of how much the pool took in `{job(path)}`")
    shown = lambda xs: ", ".join(f"{x:,}" for x in xs)
    return table([(f"{how[kind]} {ms} ms after a copy", AWAY[FAR if far else NEAR], shown(c.get(PLAIN, [])), shown(c.get(WITH, []))) for (far, kind, ms), c in sorted(cell.items())])


def times():
    """What each of the three times found that all of it ran: this one, and the two in prove/again."""
    global found
    here, out = found, []
    for results in [here, *map(load, sorted(glob.glob("prove/again/prove-*")))]:
        found = results; made_in = [r["about"].get("run") or "0" for p, r in found.items() if p not in short and PLAIN not in r]
        broken = {side: [r["later_without_earlier"] > 0 for _, (_, s, _), rounds in each(rf"(\w+), ({PLAIN}|{WITH}), (\d+) ms after the new layer began") if s == side for r in rounds if r["counts"]] for side in (PLAIN, WITH)}
        out.append(dict(run=max(made_in, key=made_in.count), told=sum(sum(c["told"]) for k, c in deaths().items() if k[2] == WITH), broken=broken,
                        upload=[sum(v) / len(v) for v in ([v["median"] for pool, _, v in each(rf"nextcloud, {side}, ms, \d") if pool == FAR] for side in (PLAIN, WITH, WAITS))]))
    found = here; return sorted(out, key=lambda t: int(t["run"]))


def again():
    return table([(f"[{number}{', on this page' if made in {r['about'].get('run') for r in found.values()} else ''}](https://github.com/mryavascann/aftersync/actions/runs/{made})", f"0 of {t['told']:,}", *[f"{sum(t['broken'][side])} of {len(t['broken'][side])}" for side in (PLAIN, WITH)], *[f"{ms:,.0f}" for ms in t["upload"]])
                  for number, t in enumerate(times(), 1) for made in (t["run"],)])


def often():
    plain, ours = ([x for t in times() for x in t["broken"][side]] for side in (PLAIN, WITH))
    return f"Whether it happens is a matter of timing. In [three runs of all this](#the-same-runs-three-times) it happened in {sum(plain)} of {len(plain)} deaths on plain virtax, and in {sum(ours)} of {len(ours)} with aftersync."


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
        if not xs: return "not run"
        a, b = (f"{x:.1f}" if x < 9.95 else f"{x:,.0f}" for x in (min(xs), max(xs))); return a if a == b else f"{a} to {b}"
    return table([(what, "1, shared" if middle(flushes[app]) < 1 else f"{middle(flushes[app]):.0f}", AWAY[pool], *[said(cell.get((app, pool, side))) for side in (PLAIN, WITH, WAITS)]) for app, what in says.items() for pool in (NEAR, FAR) if (app, pool, WITH) in cell])


def stream():
    a, b = ({side: v for _, (side,), v in each(rf"({PLAIN}|{WITH}), {what}, MB a second")} for what in ("nothing written", "while it writes 16 KiB and flushes, again and again"))
    if not a: return ""
    often = next(v for _, _, v in each("flushes a second meanwhile"))[WITH]
    return (f"A download from a machine runs at {a[WITH]['median']:.0f} MB/s with aftersync and {a[PLAIN]['median']:.0f} without. "
            f"While the machine also writes and flushes, {min(often)} to {max(often)} times a second, it is {b[WITH]['median']:.0f} MB/s with aftersync and {b[PLAIN]['median']:.0f} without.")


def proof():
    return "```text\n" + subprocess.run([sys.executable, "prove/table.py", *short], capture_output=True, text=True, check=True).stdout.rstrip() + "\n```" if short else ""


def runs():
    """Where it can be looked up, if it is known: the run with the most of the results first."""
    where, made_in = os.environ.get("GITHUB_REPO", "mryavascann/aftersync"), [r["about"].get("run") for p, r in found.items() if p not in short and PLAIN not in r]
    if None in made_in: return ""
    links = [f"[{'here' if i == 0 else 'and here'}](https://github.com/{where}/actions/runs/{run})" for i, run in enumerate(sorted(set(made_in), key=lambda run: -made_in.count(run)))]
    return f", the logs {' '.join(links)}"


def server():
    has = [r["about"]["server"] for r in found.values() if "server" in r["about"]]
    if not has: return ""
    cores, memory = (" or ".join(map(str, sorted({one[what] for one in has}))) for what in ("cores", "memory_gib"))
    return (f"Every result on this page comes from `prove/` and `film/`, run on GitHub's hosted runners ({cores} cores, {memory} GiB of memory, nested virtualisation) with virtax {next(iter(virtax))}, but for the one table that names another. "
            f"The raw results are in `prove/numbers/`{runs()}.")


if missing() and "partly" not in sys.argv: sys.exit(f"there is no result of {missing()}")
with open(README, encoding="utf-8") as f: text = f.read()
for name, make in dict(picture=picture, price=price, cuts=cuts, total=total, more=more, rates=rates, order=order, often=often, parts=parts, proof=proof, cost=cost, stream=stream, server=server, again=again).items():
    body = make(); print(f"== {name}\n{body}\n")
    if not body and "partly" not in sys.argv: sys.exit(f"nothing was found for `{name}`")
    text, n = re.subn(rf"<!-- {name} -->\n(?:.*?<!-- /{name} -->\n)?", lambda m: f"<!-- {name} -->\n{body}\n<!-- /{name} -->\n", text, flags=re.S)
    if n != 1: sys.exit(f"the README has {n} places for `{name}`")
text, n = re.subn(r"In one of these deaths records .*? came back, and nothing in between\.", lambda m: gap() or m[0], text)
if n != 1: sys.exit(f"the README has {n} places for the death that is told record by record")
if gone := [p for p in re.findall(r"\bprove/[\w./-]*\w", text) if not os.path.exists(p)]: sys.exit(f"the README names files that are not there: {gone}")
with open(README, "w", encoding="utf-8", newline="\n") as f: f.write(text)

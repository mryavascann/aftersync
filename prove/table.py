"""What the runs in the files given found, one line for each way the server died."""
import json, re, sys

SIDES, found = "(plain virtax|with aftersync)", {}
HOW = dict(gone="with its machines' disks", power="the power goes", copy="the power goes, after a copy", quiet="the power goes, all was in the pool", alone="with its disks, our program dead", stuck="the power goes, the pool was silent", off="the power goes, ours switched off")
for path in sys.argv[1:]:
    with open(path) as f: results = json.load(f)
    for name, value in results.items():
        if m := re.fullmatch(rf"(\w+), {SIDES}: (told|told and gone|the table and its index are whole)", name):
            found.setdefault((HOW.get(m[1], m[1]), m[2]), {})[m[3]] = value
        elif m := re.fullmatch(rf"(\w+), {SIDES}, (\d+) ms after the new layer began", name):
            found.setdefault((f"{HOW.get(m[1], m[1])}, {m[3]} ms", m[2]), {})["order"] = [r["later_without_earlier"] for r in value if r["counts"]]
print(f"{'the server dies':<38}{'':<18}{'rows told':>12}{'of them gone':>14}  table and index whole")
for (kind, side), v in found.items():
    if "told" in v: print(f"{kind:<38}{side:<18}{sum(v['told']):>12,}{sum(v['told and gone']):>14,}  {', '.join(sorted(set(map(str, v['the table and its index are whole']))))}")
if any("order" in v for v in found.values()):
    print(f"\n{'the server dies, so long after a copy':<38}{'':<18}{'later writes there, earlier ones not':>38}")
    for (kind, side), v in found.items():
        if "order" in v: print(f"{kind:<38}{side:<18}{', '.join(f'{n:,}' for n in v['order']):>38}")

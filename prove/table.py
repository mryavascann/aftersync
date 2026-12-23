"""What the runs in the files given found, one line for each way the server died."""
import json, re, sys

SIDES, found = "(plain virtax|with aftersync)", {}
for path in sys.argv[1:]:
    with open(path) as f: results = json.load(f)
    for name, value in results.items():
        if m := re.fullmatch(rf"(\w+), {SIDES}: (told|told and gone|the table and its index are whole)", name):
            found.setdefault((m[1], m[2]), {})[m[3]] = value
        elif m := re.fullmatch(rf"(\w+), {SIDES}, (\d+) ms after the new layer began", name):
            found.setdefault((f"{m[1]}, {m[3]} ms after a copy began", m[2]), {})["order"] = [r["later_without_earlier"] for r in value if r["counts"]]
print(f"{'the server died':<38}{'':<18}{'rows told':>12}{'of them gone':>14}  table and index whole")
for (kind, side), v in found.items():
    if "told" in v: print(f"{kind:<38}{side:<18}{sum(v['told']):>12,}{sum(v['told and gone']):>14,}  {', '.join(sorted(set(map(str, v['the table and its index are whole']))))}")
if any("order" in v for v in found.values()):
    print(f"\n{'the server died':<38}{'':<18}{'later writes there, earlier ones not':>38}")
    for (kind, side), v in found.items():
        if "order" in v: print(f"{kind:<38}{side:<18}{', '.join(f'{n:,}' for n in v['order']):>38}")

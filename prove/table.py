"""What the runs in the files given found, one line for each way the server died."""
import json, re, sys

found = {}
for path in sys.argv[1:]:
    for name, value in json.load(open(path)).items():
        if m := re.fullmatch(r"(\w+), (plain virtax|with aftersync): (told|told and gone|the database is sound)", name):
            found.setdefault((m[1], m[2]), {})[m[3]] = value
        elif m := re.fullmatch(r"(\w+), (plain virtax|with aftersync), (\d+) ms after the copy began", name):
            found.setdefault((f"{m[1]}, {m[3]} ms after a copy began", m[2]), {})["order"] = value["later_without_earlier"]
print(f"{'the server died':<38}{'':<18}{'rows told':>12}{'of them gone':>14}  database sound")
for (kind, how), v in found.items():
    if "told" in v: print(f"{kind:<38}{how:<18}{sum(v['told']):>12,}{sum(v['told and gone']):>14,}  {', '.join(sorted(set(map(str, v['the database is sound']))))}")
if any("order" in v for v in found.values()):
    print(f"\n{'the server died':<38}{'':<18}{'later writes there, earlier ones not':>38}")
    for (kind, how), v in found.items():
        if "order" in v: print(f"{kind:<38}{how:<18}{v['order']:>38,}")

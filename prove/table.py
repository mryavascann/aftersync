"""What the runs in the files given found, one line for each way the server died."""
import json, re, sys

SIDES, found = "(plain virtax|with aftersync)", {}
HOW = dict(gone="disk lost", power="power cut", copy="power cut after a capture", quiet="power cut, the pool had all", silent="disk lost, the pool was silent", alone="disk lost, our program dead", stuck="power cut, the pool was silent", off="power cut, ours switched off")
for path in sys.argv[1:]:
    with open(path) as f: results = json.load(f)
    for name, value in results.items():
        if m := re.fullmatch(rf"(\w+), {SIDES}: (told|told and gone|the table and its index are whole)", name):
            found.setdefault((HOW.get(m[1], m[1]), m[2]), {})[m[3]] = value
        elif m := re.fullmatch(rf"(\w+), {SIDES}, (\d+) ms after the new layer began", name):
            found.setdefault((f"{HOW.get(m[1], m[1])}, {m[3]} ms", m[2]), {})["order"] = [r["later_without_earlier"] for r in value if r["counts"]]
        elif re.fullmatch(SIDES, name) and "rows" in value:      # a death with every row that a client was told of; the fourth number of each says whether it is still there
            found[HOW[value["kind"]], name] = {"told": [len(value["rows"])], "told and gone": [sum(not row[3] for row in value["rows"])], "the table and its index are whole": [value["sound"]]}
print(f"{'the server dies':<38}{'':<18}{'acknowledged':>13}{'lost':>9}   database intact")
for (kind, side), v in found.items():
    if "told" in v: print(f"{kind:<38}{side:<18}{sum(v['told']):>13,}{sum(v['told and gone']):>9,}   {', '.join(sorted(set(map(str, v['the table and its index are whole']))))}")
if any("order" in v for v in found.values()):
    print(f"\n{'the server dies, so long after a copy':<38}{'':<18}{'later writes there, earlier ones not':>38}")
    for (kind, side), v in found.items():
        if "order" in v: print(f"{kind:<38}{side:<18}{', '.join(f'{n:,}' for n in v['order']):>38}")

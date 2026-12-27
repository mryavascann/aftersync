"""What readme.py makes of the results, tried in a clone of this repository: python3 -m unittest prove/test_readme.py"""
import json, math, os, re, subprocess, sys, tempfile, unittest

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PICTURE, WITH = "prove/numbers/silent-0/silent-0.json", "with aftersync"


class Readme(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True); self.addCleanup(temp.cleanup); self.at = temp.name + "/clone"
        subprocess.run(["git", "clone", "-q", HERE, self.at], check=True)
        for name in ("README.md", "prove/readme.py"):      # as they are here, committed or not
            with open(f"{HERE}/{name}", encoding="utf-8") as f, open(f"{self.at}/{name}", "w", encoding="utf-8", newline="\n") as to: to.write(f.read())

    def read(self):
        with open(f"{self.at}/README.md", encoding="utf-8") as f: return f.read()

    def make(self): return subprocess.run([sys.executable, "prove/readme.py", "prove/numbers"], cwd=self.at, capture_output=True, text=True, encoding="utf-8", env=os.environ | {"PYTHONIOENCODING": "utf-8"})

    def change(self, how):
        with open(f"{self.at}/{PICTURE}") as f: found = json.load(f)
        how(found[WITH])
        with open(f"{self.at}/{PICTURE}", "w") as f: json.dump(found, f)

    def refused(self, why):
        before, done = self.read(), self.make()
        self.assertNotEqual(done.returncode, 0, "it was taken"); self.assertIn(why, done.stderr); self.assertEqual(before, self.read())

    def test_it_says_what_the_results_say(self):
        before, done = self.read(), self.make(); self.assertEqual(done.returncode, 0, done.stderr); self.assertEqual(before, self.read())

    def test_a_row_lost_with_aftersync_in_the_picture_is_refused(self):
        def lose(r): r["rows"][5][3] = 0; r["gone"] = 1
        self.change(lose); self.refused("rows are gone with aftersync")

    def test_the_picture_is_counted_from_its_rows(self):
        def lose(r): r["rows"][5][3] = 0      # and `gone` goes on saying 0
        self.change(lose); self.refused("rows are gone with aftersync")

    def test_the_deaths_add_up(self):
        self.make(); text = self.read(); last = [line.split("|")[-2] for name in ("cuts", "more") for line in re.search(rf"<!-- {name} -->\n(.*?)<!-- /{name} -->", text, re.S)[1].splitlines()]
        self.assertEqual(sum(math.prod(map(int, x.split("×"))) for x in last), 59)      # three of the 56 rounds were two power cuts each
        self.assertIn("the server died 59 times with aftersync", text)

    def test_all_three_times_are_in_it(self):
        self.make(); text = self.read(); rows = re.search(r"<!-- again -->\n(.*?)<!-- /again -->", text, re.S)[1].splitlines(); self.assertEqual(len(rows), 3)
        broken = [tuple(map(int, re.fullmatch(r" (\d+) of (\d+) ", row.split("|")[3]).groups())) for row in rows]
        self.assertIn(f"in {sum(b for b, _ in broken)} of {sum(n for _, n in broken)} deaths on plain virtax", text); self.assertEqual(sum(n for _, n in broken), 24)

    def test_a_row_lost_in_another_of_the_three_is_refused(self):
        path = f"{self.at}/prove/again/prove-53/near/near.json"
        with open(path) as f: found = json.load(f)
        found["gone, with aftersync: told and gone"][0] = 1
        with open(path, "w") as f: json.dump(found, f)
        self.refused("rows are gone with aftersync")


if __name__ == "__main__": unittest.main()

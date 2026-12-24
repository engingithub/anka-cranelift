"""Regression checks for HI02's MIR joins and recorded evidence."""
import csv
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest

audit = runpy.run_path(str(Path(__file__).with_name("audit-hi02-indirect.py")))
out = audit["OUT"]


def read_rows(path):
    with path.open() as stream:
        return list(csv.DictReader(stream, delimiter="\t"))


class Indirect(unittest.TestCase):
    def test_trait_and_transfer(self):
        loc = ("os.rs", "12", "1", "12", "6")
        statements = [(loc, "_1 = &mut _3;"), (loc, "_2 = move _1;"),
                      (loc, "_4 = <P as FnMut<()>>::call_mut(copy _1, ()) -> [return: bb2];")]
        self.assertEqual(list(audit["first_uses"](statements)),
                         [(loc, "12:<P as FnMut<()>>::call_mut;12:transfer")])

    def test_ambiguous_and_unused(self):
        loc = ("os.rs", "5")
        statements = [(loc, "_1 = &mut _2;"), (loc, "_1 = move _9;"), (loc, "_3 = &mut _4;")]
        self.assertEqual(list(audit["first_uses"](statements)),
                         [(loc, "multiple definitions"), (loc, "no move/copy")])

    def test_cycle_and_missing_target(self):
        def body(name, callee):
            return [f"fn {name}() {{\n",
                    f"    _0 = {callee}() -> [return: bb2]; // scope 0 at src/anka64/os.rs:1:2: 1:3\n",
                    "}\n"]
        lines = body("a", "b") + body("b", "a")
        lines.insert(-1, body("b", "Fabric::tick")[1])
        row = dict(group="os", kind="route", target="a")
        helpers, _, _ = audit["analyze"](lines, out, [row])
        self.assertEqual(helpers[0][-2:], ["", "Fabric::tick"])
        with self.assertRaises(ValueError):
            audit["analyze"](lines, out, [dict(row, target="absent")])

    def test_full_join(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "current.tsv"
            path.write_bytes((audit["BASE"] / "sites.tsv").read_bytes())
            delta = (out / "indirect.diff").read_bytes()
            if delta:
                subprocess.run(["patch", "-s", str(path)], input=delta, check=True, cwd=tmp)
            sites = read_rows(path)
        actual = [(int(i), r["kind"], r["target"]) for r in read_rows(out / "helpers.tsv")
                  for i in r["current_lines"].split(",")]
        actual.extend((int(r["current_line"]), "borrow-mut", r["type"])
                      for r in read_rows(out / "borrows.tsv"))
        expected = [(i, r["kind"], r["target"]) for i, r in enumerate(sites, 2)
                    if r["group"] == "os" and r["kind"] in ("borrow-mut", "route", "passes-machine-value")]
        self.assertEqual(sorted(actual), expected)
        self.assertEqual(len(expected), 1575)

    def test_retirement_and_provisioning(self):
        self.assertEqual([(r["line"], r["type"]) for r in read_rows(out / "replacements.tsv")],
                         [("180", "Anka64Core"), ("142", "Fabric"), ("42", "Fabric")])
        self.assertEqual([r["line"] for r in read_rows(out / "borrows.tsv")
                          if "BTreeMap" in r["consumers"] and "::remove" in r["consumers"]],
                         ["161", "182", "91", "450"])

    def test_same_inputs(self):
        receipt = json.loads((out / "indirect-tests.json").read_text())
        self.assertEqual(receipt["inputs"], json.loads((out / "indirect-inputs.json").read_text()))
        self.assertEqual(len(set(receipt["passed"])), 17)


if __name__ == "__main__":
    unittest.main()

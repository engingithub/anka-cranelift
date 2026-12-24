"""Regression checks for the HI02 review index."""
import csv
import io
from pathlib import Path
import runpy
import unittest

audit = runpy.run_path(str(Path(__file__).with_name("audit-hi02.py")))


class Classification(unittest.TestCase):
    def test_covers_each_in_scope_site_once(self):
        table, counts = audit["render"]()
        self.assertEqual(table, audit["OUT"].read_text())
        rows = list(csv.DictReader(io.StringIO(table), delimiter="\t"))
        with (audit["BASE"] / "sites.tsv").open() as source:
            data = list(csv.DictReader(source, delimiter="\t"))
        expected = {n for n, row in enumerate(data, 2) if row["group"] == "os"
                    and row["kind"] in {"call", "indirect", "field-write"}}
        self.assertEqual(len(rows), len(expected))
        self.assertEqual({int(row["hi01_line"]) for row in rows}, expected)
        for row in rows:
            original = data[int(row["hi01_line"]) - 2]
            for key in ("file", "line", "column", "kind", "target"):
                self.assertEqual(row[key], original[key])
        audit["check_groups"]((audit["ROOT"] / "docs/HI02.md").read_text(), counts)

    def test_no_fallback_for_unknown_or_duplicate_methods(self):
        with self.assertRaises(ValueError):
            audit["rules"]("object Fabric grant\ngrant Fabric grant")
        with self.assertRaises(KeyError):
            audit["classify"](dict(file="os.rs", line="1", kind="call",
                                    target="Other::grant"), audit["rules"](audit["RULES"]))

    def test_unreviewed_callbacks_and_writes_fail(self):
        for kind in ("field-write", "indirect"):
            with self.assertRaises(ValueError):
                audit["classify"](dict(file="os.rs", line="1", kind=kind), {})

    def test_document_drift_fails(self):
        for doc in ("", "| grant | 2 |", "| grant | 1 |\n| grant | 1 |"):
            with self.assertRaises(ValueError):
                audit["check_groups"](doc, {"grant": 1})

    def test_policy_and_machine_effects_are_separate(self):
        rules = audit["rules"](audit["RULES"])
        for method, group in [("Anka64Core::step", "progress"),
                              ("ValidatedPointerProgram::from_image", "manifest"),
                              ("Anka64Core::admit_pointer_program", "admit"),
                              ("Anka64Core::write_syscall_result", "event"),
                              ("Anka64Core::commit_file_reference", "typed"),
                              ("Fabric::grant", "grant")]:
            self.assertEqual(group, rules[method])


if __name__ == "__main__":
    unittest.main()

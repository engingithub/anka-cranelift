"""Regression checks for the HI02 review index."""
from collections import Counter
import csv
import hashlib
import json
import subprocess
import tempfile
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

    def test_dispatch_profile(self):
        base = audit["BASE"]
        default = json.loads((base / "default.json").read_text())
        dispatch = json.loads((base / "dispatch.json").read_text())
        for key in ("inputs", "head", "rustc", "config", "os_calls", "os_targets"):
            self.assertEqual(dispatch[key], default[key])
        self.assertIn("qemu-kernel", dispatch["command"])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sites.tsv"
            path.write_bytes((base / "sites.tsv").read_bytes())
            subprocess.run(["patch", "-s", str(path)], cwd=tmp, check=True,
                           input=(base / "dispatch.diff").read_bytes())
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), dispatch["sites_sha256"])
            with path.open() as f:
                rows = list(csv.DictReader(f, delimiter="\t"))
        self.assertEqual(Counter(r["group"] + "/" + r["kind"] for r in rows), dispatch["counts"])
        with (base / "sites.tsv").open() as f:
            original = list(csv.DictReader(f, delimiter="\t"))

        def os_sites(data):
            return Counter((r["caller"], r["kind"], r["target"]) for r in data if r["group"] == "os")

        before, after = os_sites(original), os_sites(rows)
        self.assertFalse(before - after)
        caller = "anka64::os::run_process_with_exit_stop"
        self.assertEqual(after - before, Counter([
            (caller, "borrow-mut", "Fabric"), (caller, "borrow-mut", "Anka64Core"),
            (caller, "passes-machine-value", "core::dispatch::Driver::step"),
            (caller, "route", "anka64::os::Kernel::finish_process"),
        ]))
        receipt = json.loads((audit["OUT"].parent / "dispatch-tests.json").read_text())
        self.assertEqual(receipt["inputs"], dispatch["inputs"])
        self.assertIn("qemu-kernel", receipt["command"])
        for name in ("single_fetch_for_native_and_rust_", "tc142_stepped_receipt_",
                     "tc156_bit_field_metadata_", "tc156_masked_access_", "tc156_denials_"):
            self.assertTrue(any(t.split("::")[-1].startswith(name) for t in receipt["passed"]))

    def test_bit_field_access_and_result_are_separate(self):
        table, _ = audit["render"]()
        calls = [(r["target"].split("::")[-1], r["group"])
                 for r in csv.DictReader(io.StringIO(table), delimiter="\t")
                 if r["file"] == "os/structures.rs" and r["line"] in ("32", "33")]
        self.assertEqual(calls, [("checked_bit_field", "aggregate"), ("write_syscall_result", "event")])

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

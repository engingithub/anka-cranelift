"""Synchronization controls with temporary inputs and no real builds."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import sync_anka as sync


class SyncTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.repo = self.state / "anka"
        self.repo.mkdir()
        self.code = self.repo / "main.rs"
        self.code.write_bytes(b"old")
        self.product = self.repo / "compiler"
        self.product.write_bytes(b"image")
        self.receipt = self.state / "verified.json"
        self.replace(patch.object(sync, "STATE", self.state))
        self.replace(patch.object(sync, "PRODUCTS", {self.repo: ["compiler"]}))
        self.replace(patch.object(sync, "inputs", side_effect=self.inputs))
        self.replace(patch.object(sync.subprocess, "check_output", return_value="abc"))
        self.replace(patch.object(sync, "stages", return_value=[("build",)]))
        self.build = self.replace(patch.object(sync, "run_stage"))
        self.replace(redirect_stdout(io.StringIO()))

    def replace(self, context):
        value = context.__enter__()
        self.addCleanup(context.__exit__, None, None, None)
        return value

    def inputs(self):
        return sync.files({self.repo: ["main.rs"]})

    def run_sync(self, **options):
        return sync.sync(self.inputs(), **options)

    def test_working_tree_and_new_or_deleted_inputs(self):
        self.run_sync()
        self.run_sync()
        self.assertEqual(self.build.call_count, 1)
        self.code.write_bytes(b"new")
        self.assertEqual(self.run_sync(status=True), 1)
        self.assertEqual(self.build.call_count, 1)
        self.run_sync()
        self.assertEqual(self.run_sync(status=True), 0)
        original = self.inputs()
        self.code.unlink()
        self.assertEqual(sync.changed(original, self.inputs()), ["anka/main.rs"])
        self.assertEqual(sync.changed(self.inputs(), original), ["anka/main.rs"])

    def test_full_receipt_and_force(self):
        self.run_sync()
        self.assertEqual(self.run_sync(full=True, status=True), 1)
        self.run_sync(full=True)
        self.run_sync()
        self.assertEqual(self.build.call_count, 2)
        self.run_sync(force=True)
        self.assertEqual(self.build.call_count, 3)

    def test_failed_rebuild_does_not_certify_old_output(self):
        self.run_sync()
        original = self.receipt.read_bytes()
        self.build.side_effect = RuntimeError("incompatible ISA")
        with self.assertRaisesRegex(RuntimeError, "ISA"):
            self.run_sync(force=True)
        self.assertEqual(self.receipt.read_bytes(), original)
        self.assertEqual(self.run_sync(status=True), 1)
        self.build.side_effect = None
        self.run_sync()
        self.assertEqual(self.run_sync(status=True), 0)

    def test_input_changes_during_build(self):
        self.build.side_effect = lambda *_: self.code.write_bytes(b"edited")
        with self.assertRaisesRegex(RuntimeError, "Inputs changed"):
            self.run_sync()
        self.assertFalse(self.receipt.exists())
        self.assertEqual(json.loads((self.state / "pending.json").read_text())["stage"], "build")

    def test_missing_or_replaced_binary(self):
        self.run_sync()
        self.product.write_bytes(b"different")
        self.assertEqual(self.run_sync(status=True), 1)
        self.product.unlink()
        with self.assertRaisesRegex(RuntimeError, "Missing product"):
            self.run_sync()
        self.assertEqual(self.run_sync(status=True), 1)

    def test_watch_waits_for_stable_inputs(self):
        samples = [{"file": x} for x in "abbbccd"]
        with patch.object(sync, "inputs", side_effect=samples), patch.object(sync, "sync") as run, \
                patch.object(sync.time, "sleep"), self.assertRaises(StopIteration):
            sync.watch(False, 1)
        self.assertEqual([call.args[0]["file"] for call in run.call_args_list], ["b", "c"])


if __name__ == "__main__":
    unittest.main()

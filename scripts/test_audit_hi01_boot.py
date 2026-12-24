"""Regression checks for the HI01 launch-order observer."""
from pathlib import Path
import runpy
import unittest

analyze = runpy.run_path(str(Path(__file__).with_name("audit-hi01-boot.py")))["analyze"]


class LaunchOrder(unittest.TestCase):
    prepared = [["prepared", "1", "0"], ["prepared", "2", "20496"]]
    check = [["check", "true"]]
    accepted = [["commit", "1"], ["result", "true"]]
    denied = [["result", "false"]]
    fetch = [["request", "2", "20496"], ["fetched", "2", "20496"]]

    def test_supervisor_can_fetch_before_commit(self):
        rows = self.prepared + [["request", "1", "4"], ["fetched", "1", "4"]]
        observed = analyze("allowed", rows + self.check + self.accepted + self.fetch)
        self.assertEqual(observed["child_fetch_observed"], 1)

    def test_reject_early_or_missing_child_fetch(self):
        ready = self.prepared + self.check
        for rows in (ready + self.fetch + self.accepted, ready + self.accepted,
                     ready + self.accepted + self.fetch[:1],
                     ready + self.accepted + [["request", "2", "0"]] + self.fetch):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                analyze("allowed", rows)

    def test_rejected_or_unwound_launch_must_never_fetch(self):
        for case in ("revoked", "stale-time", "default-deny", "unwind"):
            rows = self.prepared + self.check + ([] if case == "unwind" else self.denied)
            self.assertEqual(analyze(case, rows)["child_fetch_observed"], 0)
            with self.subTest(case=case), self.assertRaises(ValueError):
                analyze(case, rows + self.fetch[:1])

    def test_developer_run_cannot_stand_in_for_stored_execution(self):
        rows = self.prepared + self.fetch
        self.assertEqual(analyze("developer", rows)["child_fetch_observed"], 1)
        with self.assertRaises(ValueError):
            analyze("allowed", rows)


if __name__ == "__main__":
    unittest.main()

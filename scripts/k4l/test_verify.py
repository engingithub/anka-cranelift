"""Negative controls for the trace checker, without rebuilding Anka."""
from pathlib import Path
from shutil import copytree
from tempfile import TemporaryDirectory
from unittest import TestCase, main

from verify import verify

BASE = Path(__file__).resolve().parents[2]/"docs/evidence/k4l"


class WitnessTests(TestCase):
    def test_recorded(self):
        verify(BASE)

    def test_corruptions(self):
        for name, old, new in [
            ("callable", "HANDLE 0 0 2 0", "HANDLE 0 1 2 0"),
            ("single-step", "FETCH 2 32 b0000001", "FETCH 2 32 b0000000"),
            ("callable", "DERIVE 2 0 1 0 64", "DERIVE 2 0 1 0 65"),
            ("mismatched-size", "WAIT_RESULT 2 0", "WAIT_RESULT 0 0"),
            ("no-rx", "RETURN", "FETCH 2 32 b0000001\nRETURN"),
            ("no-control", "domains=0", "domains=1"),
            ("bad-entry", "RETURN", "FETCH 0 0 5ac01000\nRETURN"),
        ]:
            with self.subTest(case=name, change=new), TemporaryDirectory() as tmp:
                root = copytree(BASE, Path(tmp)/"witness")
                trace = root/(name+".trace")
                self.assertIn(old, trace.read_text())
                trace.write_text(trace.read_text().replace(old, new))
                with self.assertRaises(ValueError):
                    verify(root)


if __name__ == "__main__":
    main()

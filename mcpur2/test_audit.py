"""Exercise the review against a disposable Git history."""
from pathlib import Path
import tempfile
import unittest

from audit import changes, git


class AuditTest(unittest.TestCase):
    def test_review_scope(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git(root, "init", "-q")
            cpu = root / "src/anka64/core.rs"
            cpu.parent.mkdir(parents=True)
            cpu.write_text("original")
            git(root, "add", ".")
            git(root, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                "commit", "--no-gpg-sign", "-qm", "fixture")
            base = git(root, "rev-parse", "HEAD").strip()
            (root / "README.md").write_text("unrelated")
            self.assertEqual(changes(root, base), [])
            cpu.write_text("changed")
            expected = [("CPU", "src/anka64/core.rs")]
            self.assertEqual(changes(root, base), expected)
            git(root, "add", "src")
            self.assertEqual(changes(root, base), expected)
            git(root, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                "commit", "--no-gpg-sign", "-qm", "upstream")
            self.assertEqual(changes(root, base), expected)
            cpu.unlink()
            fabric = root / "src/anka64/fabric/new.rs"
            fabric.parent.mkdir()
            fabric.write_text("new module")
            self.assertEqual(changes(root, base),
                             expected + [("memory and authority", "src/anka64/fabric/new.rs")])


if __name__ == "__main__":
    unittest.main()

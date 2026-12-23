"""Require exact Kleis outcomes, including explicit Z3 counterexamples."""
from pathlib import Path
import runpy

HERE = Path(__file__).resolve().parent
THEORIES = HERE.parent / "theories"
check = runpy.run_path(str(HERE / "check-kernel-entry.py"))["check"]
check(THEORIES / "guest_fabric.kleis", 10)
check(THEORIES / "guest_fabric_false_witnesses.kleis", 6, negative=True)
print("Guest Fabric: 10 checks passed and 6 false claims disproved")

"""Require exact Kleis outcomes, including explicit Z3 counterexamples."""
from pathlib import Path
import runpy

HERE = Path(__file__).resolve().parent
THEORIES = HERE.parent / "theories"
check = runpy.run_path(str(HERE / "check-kernel-entry.py"))["check"]
check(THEORIES / "guest_schedule.kleis", 7)
check(THEORIES / "guest_schedule_false_witnesses.kleis", 4, negative=True)
print("Guest scheduling: 7 checks passed and 4 false claims disproved")

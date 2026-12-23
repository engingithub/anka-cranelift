"""Check the proposed placement gate independently from reference behavior."""
from pathlib import Path
import runpy
import tempfile

root = Path(__file__).resolve().parents[1]
check = runpy.run_path(str(root / "scripts/check-kernel-entry.py"))["check"]
model = root / "theories/fabric_placement.kleis"
check(model, 7)
check(model.with_name("fabric_placement_false_witnesses.kleis"), 3, negative=True)
print("7 placement obligations passed, 3 false witnesses disproved")
with tempfile.TemporaryDirectory() as directory:
    source = model.read_text()
    for guard, law in [
        ("saved = live ∧ ", "FP03"),
        ("cached = base + off ∧ ", "FP04"),
        ("auth ∧ ", "FP06"),
        ("off + len ≤ size ∧ ", "FP07"),
        (" ∧ base + off + len ≤ hi", "FP07"),
        ("ok ∧ i ≥ start", "FP05"),
    ]:
        if source.count(guard) != 1:
            raise SystemExit(f"Expected one occurrence of {guard}")
        copy = Path(directory) / model.name
        copy.write_text(source.replace(guard, "i ≥ start" if law == "FP05" else ""))
        check(copy, 7, mutation=law)
        print(f"{law} detected removal of {guard}")

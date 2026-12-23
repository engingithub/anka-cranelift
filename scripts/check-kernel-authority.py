"""Check SH02 against SH01 and the neighboring Anka CPU. Run from any cwd."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
THEORY = ROOT / "theories/kernel_authority.kleis"
NEGATIVE = THEORY.with_name("kernel_authority_false_witnesses.kleis")
ENTRY = THEORY.with_name("kernel_entry.kleis")

# Reuse SH01's strict parser for Kleis output. Disproof, parser failure and
# unknown are distinct outcomes. Loading the module does not run its main.
entry = runpy.run_path(str(Path(__file__).with_name("check-kernel-entry.py")))
check = entry["check"]

# A broken policy should be detected by the named proof, even when the
# mutation also invalidates further obligations. Modify disposable copies.
MUTATIONS = [
    ("linked ∧ g = t", "linked", "KA03"),
    ("∧ cpu ∧ covered", "∧ covered", "KA04"),
    ("u ≠ k ∧ ke_ready", "true ∧ ke_ready", "KA06"),
    ("n ≤ base - a", "true", "KA07"),
    ("op ≠ 4 ∧ a ≤ key", "a ≤ key", "KA07"),
    ("need ≤ ordinary then need", "need ≤ ordinary + slots then need", "KA09"),
    ("if held then 0 else 1", "if held then 1 else 1", "KA14"),
    ("ke_next(p,ka_free(f) > 0,ready,allow,bound,false)",
     "ke_next(p,ka_free(f) > 0,ready,allow,true,false)", "KA12"),
]


def scenarios(directory):
    # The healthy SH01 graph has one fork. Exercise each active phase with
    # both decisions and independently chosen environment effects. Include
    # a disjoint update and an attempted overwrite of the entire bank.
    effects = [
        ("drop", 0, 0, 1), ("revoke", 1, 1, 1), ("rebind", 2, 2, 1),
        ("dma", 3, 0, 5), ("pool", 4, 0, 5), ("unknown", 5, 0, 1),
        ("outside", 1, 5, 1),
    ]
    tests = []
    for p, outcomes in enumerate([(1, 1), (2, 2), (4, 3), (6, 6), (7, 7)]):
        for decision, dest in zip(("false", "true"), outcomes):
            for label, op, start, width in effects:
                ready = f"ka_ready_after({op},{start},{width},0)"
                held = str(p != 0).lower()
                # Empty ordinary pool and a further failed request.
                slot = f"ka_slot(0,1,ka_free({held})) > 0"
                tests.append(
                    f'example "phase {p} decision {decision} {label}" {{ assert('
                    f'ke_next({p},{slot},{ready},{decision},true,false) = {dest} ∧ '
                    f'ke_frame({p},{held},{slot},{ready},true) = {str(p < 3).lower()} ∧ '
                    f'ke_domain({p},{held},{slot},{ready}) = {str(p < 3).lower()}) }}'
                )
    path = directory / "scenarios.kleis"
    path.write_text('import "kernel_authority.kleis"\n' + "\n".join(tests) + "\n")
    check(path, len(tests))
    print(f"{len(tests)} SH01 control, frame and bank comparisons passed")


def main():
    subprocess.run(["kleis", "--version"], check=True)
    check(THEORY, 16)
    check(NEGATIVE, 8, negative=True)
    print("16 SH02 proofs passed, 8 false witnesses disproved")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        shutil.copy(ENTRY, directory)
        copy = Path(shutil.copy(THEORY, directory))
        scenarios(directory)
        source = THEORY.read_text()
        for old, replacement, law in MUTATIONS:
            if source.count(old) != 1:
                raise SystemExit(f"Mutation target changed: {old}")
            copy.write_text(source.replace(old, replacement))
            check(copy, 16, mutation=law)
            print(f"{law} detected mutation of {old}")
    subprocess.run(["cargo", "test", "--locked", "--test", "kernel_authority"],
                   cwd=ROOT, check=True)


if __name__ == "__main__":
    main()

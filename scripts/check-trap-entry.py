"""Cross-check SH03's control and resource markings against actual editor arcs."""
from itertools import product
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
THEORY = ROOT / "theories/trap_entry.kleis"
GRAPH = THEORY.parent / "graph-editor/trap_entry.kleis"
check = runpy.run_path(str(Path(__file__).with_name("check-kernel-entry.py")))["check"]
# Independent transition oracle. Keep labels because distinct injections
# can reach exactly the same quarantine marking.
PHASES = "frozen reserved captured checked fetch stack service no_image quarantine observed".split()
PASS = "reserve capture preflight publish fetch_ok stack_ok".split()
FAIL = "no_slot copy_fault invalid changed fetch_fault stack_fault".split()
OBSERVE = ["observe_service", "observe_empty", "observe_saved"]
RESOURCES = [set(), {"shadow"}, {"image"}, {"image"}, {"image", "bank"},
             {"image", "bank"}, {"image", "bank"}, set(), {"image"}, set()]
MARKS = [frozenset({name} | rs) for name, rs in zip(PHASES, RESOURCES)]


def edges(i):
    if i < 6:
        return {PASS[i]: i + 1, FAIL[i]: 7 if i < 2 else 8}
    return {OBSERVE[i - 6]: 9} if i < 9 else {}


def explore(path):
    check_editor_net(path, MARKS, edges, "frozen", OBSERVE)


def compare(tmp):
    # Check both outcomes even at sinks, where neither may fire.
    tests = []
    for p in range(9):
        f = str("image" in MARKS[p]).lower()
        k = str("bank" in MARKS[p]).lower()
        for ok in ("true", "false"):
            dest = edges(p)[(PASS if ok == "true" else FAIL)[p]] if p < 6 else 9
            terms = [f"ta_next({p},{ok}) = {dest}"]
            if p < 6:
                for key, call in [
                    ("shadow", f"ta_reserved({p},{ok})"),
                    ("image", f"ta_frame({p},{f},{ok})"),
                    ("bank", f"ta_bank({p},{k},{ok})"),
                ]:
                    terms.append(f"({call} = {str(key in MARKS[dest]).lower()})")
            tests.append(f'example "step {p} {ok}" {{ assert(' + " ∧ ".join(terms) + ") }")
    # Independently test the descriptor generation and all five validation bits.
    for bits in product((False, True), repeat=6):
        flags = ",".join(str(b).lower() for b in bits[1:])
        current = 7 if bits[0] else 8
        tests.append(f'example "commit {len(tests)}" {{ assert('
                     f'ta_publish(7,{current},{flags}) = {str(all(bits)).lower()}) }}')
    path = tmp / "steps.kleis"
    path.write_text('import "trap_entry.kleis"\n' + "\n".join(tests) + "\n")
    check(path, len(tests))
    print(f"{len(tests)} control, resource and publication checks passed")


def main():
    subprocess.run(["kleis", "--version"], check=True)
    check(THEORY, 15)
    check(THEORY.with_name("trap_entry_false_witnesses.kleis"), 9, negative=True)
    print("15 SH03 proofs passed, 9 false witnesses disproved")
    explore(GRAPH)
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        for name in ["kernel_entry", "kernel_authority", "trap_entry"]:
            shutil.copy(THEORY.with_name(name + ".kleis"), tmp)
        compare(tmp)
        source = THEORY.read_text()
        for old, new, law in [
            ("p = 3 ∨ k", "p = 2 ∨ k", "TE03"),
            ("entry = current ∧ complete", "complete", "TE05"),
            ("ta_sp(k : Bool, u : ℤ, v : ℤ) = ta_lane(k,u,v)",
             "ta_sp(k : Bool, u : ℤ, v : ℤ) = u", "TE04"),
            ("if ok then caller else 0", "if ok then prior else 0", "TE07"),
            ("old ∨ posted", "posted", "TE09"),
            ("pc ≤ 18446744073709551611", "pc ≤ 18446744073709551615", "TE10"),
            ("if k then false else prior", "prior", "TE14"),
            ("p = 5 ∧ k ∧ granted", "p = 5 ∧ k", "TE15"),
        ]:
            if source.count(old) != 1:
                raise ValueError(f"mutation target changed: {old}")
            (tmp / THEORY.name).write_text(source.replace(old, new))
            check(tmp / THEORY.name, 15, mutation=law)
            print(f"{law} detected mutation of {old}")
    subprocess.run(["cargo", "test", "--locked", "--test", "trap_entry"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()

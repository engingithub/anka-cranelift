"""SH04. Verify the saved graph, Kleis obligations and reference CPU behavior."""
from itertools import product
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
THEORY = ROOT / "theories/trap_return.kleis"
GRAPH = THEORY.parent / "graph-editor/trap_return.kleis"
check = runpy.run_path(str(Path(__file__).with_name("check-kernel-entry.py")))["check"]

# Phase zero packs image and bank into the SH03 service token. After
# freeze they are explicit. Only observation may consume a quarantined image.
PHASES = "service inspect bound checked staged resumed quarantine observed".split()
SUCCESS = "freeze authenticate validate stage publish".split()
FAIL = [None, "bad_frame", "stale_target", "bad_result", "changed"]
OBSERVE = ["observe_return", "observe_failure"]
LIVE = {"image", "bank"}
RESOURCES = [set(), LIVE, LIVE, LIVE, LIVE | {"staging"}, set(), {"image"}, set()]
MARKS = [frozenset({name} | parts) for name, parts in zip(PHASES, RESOURCES)]


def edges(i):
    if i == 0:
        return {"freeze": 1}
    if i <= 4:
        return {SUCCESS[i]: i + 1, FAIL[i]: 6}
    return {OBSERVE[i - 5]: 7} if i < 7 else {}


def compare(tmp):
    tests = []

    def add(case, expression):
        tests.append(f'example "{case} {len(tests)}" {{ assert({expression}) }}')

    for p in range(7):
        for ok in ["false", "true"]:
            dest = 7
            if p <= 4:
                action = SUCCESS[p] if ok == "true" or p == 0 else FAIL[p]
                dest = edges(p)[action]
            terms = [f"tr_next({p},{ok}) = {dest}"]
            if p <= 4:
                for token, call in [
                    ("image", f"tr_remaining(true,tr_pop({p},{ok}))"),
                    ("bank", f"tr_bank({p},{ok})"),
                    ("staging", f"tr_stage({p},{ok})"),
                ]:
                    terms.append(f"({call} = {str(token in MARKS[dest]).lower()})")
            add("phase", " ∧ ".join(terms))

    # At most one of the 64 final snapshots can publish. Check the actual
    # phase and pop result against the same independent expected outcome.
    for bits in product((False, True), repeat=6):
        f, b, d, r, same, quiet = [str(bit).lower() for bit in bits]
        args = f"{f},{b},{d},{r},7,{7 if bits[4] else 8},{quiet}"
        add("commit", f"(tr_release(4,{args}) = {str(all(bits)).lower()}) ∧ "
            f"tr_advance(4,{args}) = {5 if all(bits) else 6}")

    for lane in range(16):
        for write, policy, scalar in product((False, True), repeat=3):
            valid = not write or (lane <= 12 and policy and scalar)
            add("scalar", f"tr_results({str(write).lower()},{lane},{str(policy).lower()},"
                f"{str(scalar).lower()}) = {str(valid).lower()}")
    path = tmp / "cases.kleis"
    path.write_text('import "trap_return.kleis"\n' + "\n".join(tests) + "\n")
    check(path, len(tests))
    print(f"{len(tests)} phase, commit and scalar-lane cases passed")


def main():
    subprocess.run(["kleis", "--version"], check=True)
    check(THEORY, 19)
    check(THEORY.with_name("trap_return_false_witnesses.kleis"), 10, negative=True)
    print("19 SH04 proofs passed, 10 false witnesses disproved")
    check_editor_net(GRAPH, MARKS, edges, "service", OBSERVE)
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        for name in ["kernel_entry", "kernel_authority", "trap_entry", "trap_return"]:
            shutil.copy(THEORY.with_name(name + ".kleis"), tmp)
        compare(tmp)
        source = THEORY.read_text()
        for old, new, law in [
            ("super ∧ ticket", "ticket", "TR04"),
            ("ticket = event", "true", "TR04"),
            ("saved = live", "true", "TR05"),
            ("aligned ∧ fetch ∧ stack", "aligned ∧ stack", "TR05"),
            ("= i ≥ 0 ∧ i ≤ 12", "= i ≥ 0 ∧ i ≤ 15", "TR06"),
            ("staged = now", "true", "TR07"),
            ("present ∧ ¬commit", "present", "TR08"),
            ("then result else saved", "then result else scratch", "TR09"),
            ("saved ∧ ¬lo ∧ ¬hi", "saved ∧ ¬lo", "TR11"),
            ("if p = 2 then d", "if p = 2 then true", "TR17"),
            ("else tr_commit(f,b,d,r,x,y,q)", "else true", "TR18"),
            ("p = 4 ∧ ok", "p ≥ 3 ∧ ok", "TR15"),
        ]:
            if source.count(old) != 1:
                raise ValueError(f"mutation target changed: {old}")
            (tmp / THEORY.name).write_text(source.replace(old, new))
            check(tmp / THEORY.name, 19, mutation=law)
            print(f"{law} detected mutation of {old}")
    subprocess.run(["cargo", "test", "--locked", "--test", "trap_return"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()

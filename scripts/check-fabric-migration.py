"""Cross-check every bounded CPU/DMA interleaving against the Kleis model."""
from collections import Counter
from pathlib import Path
import runpy
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/fabric_migration.kleis"
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]

# Independent event table. A set bit denotes a holder of the old binding.
# Missing events have no effect, including duplicate completions.
TRANSITIONS = {
    1: {6: 9}, 2: {4: 3, 5: 6, 6: 10}, 3: {7: 4, 12: 6},
    4: {8: 5}, 5: {9: 7}, 6: {9: 8}, 10: {4: 6, 5: 6},
}


def advance(state, event, enabled):
    phase, pins = state
    if event in (1, 2):
        return phase, pins & ~(1 << (event - 1))
    if phase == 0:
        if event in (10, 11):
            return phase, pins | (1 << (event - 10))
        return int(event == 0 and enabled), pins
    if event == 3 and not pins and phase in (1, 9):
        return (2 if phase == 1 else 6), pins
    return TRANSITIONS.get(phase, {}).get(event, phase), pins


def bit(value):
    return "true" if value else "false"


def explore(enabled, tests):
    todo = [(0, 0)]
    seen = set()
    changes = 0
    while todo:
        phase, pins = state = todo.pop()
        if state in seen:
            continue
        seen.add(state)
        if pins and phase not in (0, 1, 9):
            raise ValueError(f"migration still has pins at {state}")
        changed = False
        for a in range(13):
            dest, holders = result = advance(state, a, enabled)
            if result != state:
                changed = True
                changes += 1
                todo.append(result)
            new = dest in (4, 5, 7)
            terms = [
                f"fm_step({phase},{a},{bit(pins&1)},{bit(pins&2)},{bit(enabled)}) = {dest}",
                f"(fm_pin({phase},{a},{bit(pins&1)},10,1) = {bit(holders&1)})",
                f"(fm_pin({phase},{a},{bit(pins&2)},11,2) = {bit(holders&2)})",
                f"fm_base({dest},4096,8192) = {8192 if new else 4096}",
                f"fm_version({dest},9,4096,8192) = {10 if new else 9}",
            ]
            tests.append(f'example "transition {enabled} {phase} {pins} {a}" '
                         + '{ assert(' + ' ∧ '.join(terms) + ') }')
        if changed == (phase in (7, 8)):
            raise ValueError(f"unexpected terminal behavior at {state}")
    expected = set(range(11)) if enabled else {0}
    if {p for p, _ in seen} != expected:
        raise ValueError(f"phase coverage mismatch: {seen}")
    print(f"enabled={enabled} {len(seen)} states, {changes} state-changing edges")


# Upper bound on remaining effective transitions once admission closes.
# Priority is not assumed among simultaneous timeout and completion events.
def rank(state):
    phase, pins = state
    holders = int(bool(pins & 1)) + int(bool(pins & 2))
    return {1: 6 + holders, 9: 2 + holders, 2: 5, 10: 2, 3: 4,
            4: 3, 5: 2, 6: 1, 7: 0, 8: 0}[phase]


def paths(state):
    # Count distinct non-stuttering schedules from admission closure.
    # Each old holder retires at most once. Self-loops can last forever.
    phase, _ = state
    if phase in (7, 8):
        return Counter({phase: 1})
    result = Counter()
    for event in range(13):
        dest = advance(state, event, True)
        if dest != state:
            if rank(dest) >= rank(state):
                raise ValueError(f"no progress on {state} -> {dest}")
            result.update(paths(dest))
    return result


check(MODEL, 9)
check(MODEL.with_name("fabric_migration_false_witnesses.kleis"), 4, negative=True)
print("9 proof obligations passed, 4 false claims disproved")
with tempfile.TemporaryDirectory() as td:
    folder = Path(td)
    shutil.copy(MODEL.with_name("fabric_placement.kleis"), folder)
    staged = Path(shutil.copy(MODEL, folder))
    tests = []
    explore(False, tests)
    explore(True, tests)
    cases = folder / "cases.kleis"
    cases.write_text('import "fabric_migration.kleis"\n' + '\n'.join(tests) + '\n')
    check(cases, len(tests))
    print(f"{len(tests)} state/action cases matched")
    counts = sum((paths((1, mask)) for mask in range(4)), Counter())
    print(f"After closure: {counts[7]} success paths, {counts[8]} abort paths")
    source = MODEL.read_text()
    for old, new, law in [
        ("p = 0 ∧ enabled", "p = 0", "FM01"),
        ("¬cpu ∧ ¬dma", "¬cpu", "FM02"),
        ("a = done then false", "a = done ∨ a = 6 then false", "FM03"),
        ("(a = 4 ∨ a = 5) then 6", "(a = 4 ∨ a = 5) then 3", "FM04"),
        ("ready ∧ fresh", "ready", "FM05"),
        ("a = issue ∧ fm_admit(p)", "a = issue", "FM08"),
        ("p = 5 ∧ a = 9", "p ≥ 4 ∧ a = 9", "FM09"),
    ]:
        if source.count(old) != 1:
            raise ValueError(old)
        staged.write_text(source.replace(old, new))
        check(staged, 9, mutation=law)
        print(f"{law} caught mutation of {old}")

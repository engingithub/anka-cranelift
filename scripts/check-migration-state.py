"""FM10. Compare atomic closure with a deliberately split census."""
from collections import deque
from pathlib import Path
import runpy
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/fabric_migration_state.kleis"
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]


def bit(value):
    return "true" if value else "false"


def explore(split, checks):
    # Each bit represents custody through the last possible effect. A write
    # overwrites the same representative byte. 0 is initial, 1 CPU, 2 DMA.
    # Record the baseline separately so a late effect is directly observable.
    start = (0, 0, 0, 0, None)
    queue = deque([(start, ())])
    visited = {start}
    bad_capture = late = None
    edges = 0
    while queue:
        (phase, pins, seen, value, baseline), trace = queue.popleft()
        if baseline is not None:
            if pins and bad_capture is None:
                bad_capture = trace
            if value != baseline and late is None:
                late = trace
        if not split and phase >= 2 and seen != pins:
            raise ValueError(f"unaccounted holder after {trace}")
        choices = []
        if phase in (0, 1):
            dest = 1 if split and phase == 0 else 2
            choices.append(("census" if dest == 1 else "close",
                            (dest, pins, pins if phase == 0 else seen, value, baseline)))
            checks.add(f"ms_close({phase},{bit(split)}) = {dest}")
            for port in (1, 2):
                expected = (pins if phase == 0 else seen) & port
                checks.add(f"ms_census({phase},{bit(pins&port)},{bit(seen&port)}) = {bit(expected)}")
        capture = phase == 2 and seen == 0
        checks.add(f"ms_capture({phase},{bit(seen&1)},{bit(seen&2)}) = {bit(capture)}")
        if capture:
            choices.append(("capture", (3, pins, seen, value, value)))
        for port, name in [(1, "CPU"), (2, "DMA")]:
            take = phase < 2 and not pins & port
            checks.add(f"ms_take({phase},{bit(pins&port)}) = {bit(take)}")
            if take:
                choices.append((f"admit {name}", (phase, pins|port, seen, value, baseline)))
            if pins & port:
                for effect in (False, True):
                    updated = port if effect else value
                    checks.add(f"ms_store({value},{port},{bit(effect)}) = {updated}")
                    action = "write" if effect else "cancel"
                    choices.append((f"{action} and fence {name}",
                                    (phase, pins & ~port, seen & ~port, updated, baseline)))
        if not choices and phase != 3:
            raise ValueError(f"unexpected stop after {trace}")
        for action, state in choices:
            edges += 1
            if state not in visited:
                visited.add(state)
                queue.append((state, trace + (action,)))
    print(f"split={split}: {len(visited)} states, {edges} edges")
    if split:
        if not bad_capture or len(bad_capture) != 4 or not late or len(late) != 5:
            raise ValueError(f"unexpected broken-census witnesses: {bad_capture}, {late}")
        print("Shortest late write:", " -> ".join(late))
    elif bad_capture or late or not any(s[4] == 1 for s in visited) or not any(s[4] == 2 for s in visited):
        raise ValueError("atomic closure failed safety or write coverage")


def main():
    check(MODEL, 14)
    check(MODEL.with_name("fabric_migration_state_false_witnesses.kleis"), 6, negative=True)
    print("14 FM10 obligations passed, 6 false claims disproved")
    checks = set()
    for split in (False, True):
        explore(split, checks)
    # Resolve both orders of each publication/revocation race. Publication
    # before revocation must still consult live rights for every later access.
    for cut, phase in enumerate([0, 6, 6, 4, 4, 4]):
        checks.add(f"ms_order({cut},7) = {phase}")
        checks.add(f"ms_order_access({cut}) = {bit(cut == 5)}")
    for requester in (1, 2):
        for ack in (1, 2):
            for ticket in (8, 9):
                for final in (False, True):
                    expected = requester == ack and ticket == 9 and final
                    checks.add(f"ms_retire({requester},{ack},9,{ticket},{bit(final)}) = {bit(expected)}")
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        for path in ("fabric_placement.kleis", "fabric_migration.kleis", MODEL.name):
            shutil.copy(MODEL.with_name(path), folder)
        cases = folder / "cases.kleis"
        cases.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "projection {i}" {{ assert({expr}) }}\n'
            for i, expr in enumerate(sorted(checks))))
        check(cases, len(checks))
        print(f"{len(checks)} distinct Kleis projection checks passed")
        source = MODEL.read_text()
        for old, new, law in [
            ("ms_apart(b,u,n)", "true", "MS01"),
            ("free ∧ credit", "free", "MS02"),
            ("ticket = reply", "true", "MS04"),
            ("if split then 1", "if true then 1", "MS05"),
            ("then pin else seen", "then false else seen", "MS06"),
            ("then w else v", "then v else v", "MS07"),
            ("at+width ≤ prefix", "at ≤ prefix", "MS08"),
            ("rights ∧ current", "current", "MS09"),
            ("x < 18446744073709551615", "x ≤ 18446744073709551615", "MS10"),
            ("captured = now", "true", "MS12"),
            ("cut > 2", "cut ≥ 2", "MS13"),
            ("ms_access((cut = 5", "ms_access((cut ≥ 3", "MS14"),
        ]:
            if source.count(old) != 1:
                raise ValueError(old)
            staged = folder / MODEL.name
            staged.write_text(source.replace(old, new))
            check(staged, 14, mutation=law)
            print(f"{law} detected mutation of {old}")


if __name__ == "__main__":
    main()

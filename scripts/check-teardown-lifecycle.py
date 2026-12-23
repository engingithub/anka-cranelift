"""FM15.01. Compare a two-port lifecycle oracle, Kleis and the DMA editor slice."""
from itertools import product
from pathlib import Path
import runpy
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_lifecycle.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name
BASE = runpy.run_path(str(ROOT / "scripts/check-migration-invariants.py"))
check, call = BASE["check"], BASE["call"]
# Authenticated issuer and whether a positive evidence bit is mandatory.
AUTH = {1: (6, False), 2: (6, False), 3: (1, True), 4: (2, False),
        5: (3, False), 6: (4, True), 7: (4, True), 8: (4, True),
        9: (2, True), 10: (5, True)}
START = (0, False, False)
END = (5, False, False)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def edges(s):
    p, cpu, dma = s
    row = {}
    if p == 0:
        if not cpu:
            row[1] = (0, True, dma)
        if not dma:
            row[2] = (0, cpu, True)
        row[3] = (1, cpu, dma)
    if p == 1:
        row[4] = (2, cpu, dma)
    if p == 2:
        if cpu or dma:
            row[5] = (3, cpu, dma)
        else:
            row[9] = (4, False, False)
    if cpu:
        row[6] = (2 if p == 3 and not dma else p, False, dma)
    if dma:
        row[7] = (2 if p == 3 and not cpu else p, cpu, False)
        if p == 3:
            row[8] = row[7]
    if p == 4:
        row[10] = END
    return row


def reachable(start, suppressed=()):
    found = {start: []}
    queue = [start]
    blocked = {}
    for s in queue:
        row = {a: t for a, t in edges(s).items() if a not in suppressed}
        if not row:
            blocked[s] = found[s]
        for a, t in row.items():
            if t not in found:
                found[t] = found[s] + [a]
                queue.append(t)
    return found, blocked


def verify_editor():
    # The observer closes the drawing only. All other edges must match
    # the full oracle in both directions at every represented marking.
    names = ["pending_pin", "pending_idle", "draining", "quarantine",
             "quiet", "scrubbing", "released", "observed"]
    states = [(1, False, True), (1, False, False), (2, False, True),
              (3, False, True), (2, False, False), (4, False, False), END]
    labels = {(1, 7): "early_final", (1, 4): "claim_idle", (2, 7): "final_dma",
              (2, 5): "deadline", (3, 7): "late_final", (3, 8): "isolate_dma",
              (2, 9): "authorize", (4, 10): "confirm"}
    rows = []
    for s in states:
        rows.append({("claim" if s[2] and a == 4 else labels[s[0], a]): states.index(t)
                     for a, t in edges(s).items()})
    rows[-1] = {"observe": len(states)}
    rows.append({})
    check_editor_net(GRAPH, [frozenset([name]) for name in names], rows.__getitem__,
                     names[0], {"observe"})


def scenarios():
    # Compare the old witness against a fresh exploration of the old net.
    old = runpy.run_path(str(ROOT / "scripts/check-migration-protocol.py"))
    arcs = old["net"]()
    mark = old["START"]
    for name in ("issue_dma", "revoke"):
        mark = old["choices"](mark, arcs)[name]
    require(set(old["choices"](mark, arcs)) == {"reply_dma", "cancel_dma"}, mark)

    after = edges(edges(START)[2])[3]
    found, blocked = reachable(after, {7})
    require(found[END] == [4, 5, 8, 9, 10] and set(blocked) == {END}, found)
    require(reachable(after, {7, 8})[1] == {(3, False, True): [4, 5]}, "lost DMA wait")
    both = edges(edges(edges(START)[1])[2])[3]
    require(reachable(both, {6, 7})[1] == {(3, True, False): [4, 5, 8]}, "lost CPU wait")
    print("Silent DMA: claim -> deadline -> isolation -> authorize -> confirm")
    print("Absent DMA evidence or silent CPU: pin retained in quarantine")


def main():
    check(MODEL, 8)
    verify_editor()
    scenarios()
    states, blocked = reachable(START)
    require(len(states) == 17 and set(blocked) == {END}, states)
    tests = []
    for s in states:
        row = edges(s)
        tests.append(call("td_valid", *s))
        # All six roles, an unknown issuer, stale scope and missing proof.
        # Also check opcodes just outside the defined range.
        for op, role, scope, proof in product(range(12), range(7), (False, True), (False, True)):
            expected, evidence = AUTH.get(op, (None, False))
            event = (*s, op, role, scope, proof)
            if op in row and scope and role == expected and (proof or not evidence):
                tests.append(call("td_step", *event, *row[op]))
            else:
                tests.append("¬" + call("td_enabled", *event))

    faults = (
        ("TD03", "role = 1 ∧ proof", "role = 1"),
        ("TD04", "role = 2 ∧ p = 1", "role = 6 ∧ p = 1"),
        ("TD02", "    scope ∧", "    true ∧"),
        ("TD05", "op ≠ 7 ∧ op ≠ 8", "op ≠ 7 ∧ op ≠ 8 ∧ op ≠ 5"),
        ("TD05", "proof ∧ p = 3 ∧ d", "p = 3 ∧ d"),
        ("TD06", "role = 4 ∧ proof ∧ c", "role = 4 ∧ c"),
        ("TD07", "¬c ∧ ¬d\n     else op", "¬c\n     else op"),
        ("TD07", "role = 5 ∧ proof", "role = 5"),
        ("TD08", "role = 2 ∧ p = 1", "role = 2 ∧ p = 1 ∧ td_open(p)"),
    )
    with tempfile.TemporaryDirectory() as tmp:
        theory = Path(tmp) / MODEL.name
        source = MODEL.read_text()
        theory.write_text(source)
        batch = Path(tmp) / "probe.kleis"
        for i in range(0, len(tests), 500):
            group = tests[i:i+500]
            batch.write_text(f'import "{MODEL.name}"\n' + "".join(
                f'example "probe {i+j}" {{ assert({expr}) }}\n' for j, expr in enumerate(group)))
            check(batch, len(group))
        # Mutate only the implementation and preserve the theorem text.
        rules, laws = source.split('example "TD01', 1)
        for law, before, after in faults:
            require(rules.count(before) == 1, before)
            theory.write_text(rules.replace(before, after) + 'example "TD01' + laws)
            check(theory, 8, mutation=law)
    print(f"FM15.01: 8 obligations, {len(states)} states, {len(tests)} probes, "
          f"{len(faults)} mutations detected")


if __name__ == "__main__":
    main()

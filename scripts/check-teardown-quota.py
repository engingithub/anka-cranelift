"""FM15.05. Check a finite product against an independent holder-set oracle."""
from itertools import product
from pathlib import Path
import runpy
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_quota.kleis"
RC = runpy.run_path(str(ROOT / "scripts/check-teardown-reclamation.py"))
check, require, call = (RC[k] for k in ("check", "require", "call"))
# Live states are sets of holders. Use separate markers for retained debt.
STATES = [None, {"owner"}, {"guest"}, {"owner", "guest"}, "held", "clearing"]


def oracle(s, event, valid, used, limit):
    slot = STATES[s]
    if not valid:
        return s
    if slot is None and used < limit:
        return {1: 1, 2: 3}.get(event, s)
    if isinstance(slot, set) and event in (3, 4):
        remaining = slot - {"owner" if event == 3 else "guest"}
        return STATES.index(remaining or "held")
    return {("held", 5): 5, ("clearing", 6): 0}.get(
        (slot, event), s) if isinstance(slot, str) else s


def explore(probes, qa, qb):
    # Two candidate slots per domain. The quota may be smaller than
    # the inventory. Reuse folds fresh identities into the same state.
    initial = (0,) * 4
    seen, todo = {initial}, [initial]
    attempts = 0
    for state in todo:
        for domain, cap in enumerate((qa, qb)):
            base = domain * 2
            local = state[base:base+2]
            used = sum(map(bool, local))
            require(used <= cap, state)
            for i, a, ok in product(range(base, base+2), range(1, 7), (False, True)):
                attempts += 1
                args = (state[i], a, ok, used, cap)
                n = oracle(*args)
                target = state[:i] + (n,) + state[i+1:]
                charge = sum(map(bool, target[base:base+2]))
                probes.add(f"{call('tq_next', *args)} = {n} ∧ {call('tq_used', *args)} = {charge}")
                if target not in seen:
                    seen.add(target)
                    todo.append(target)
        # Even with A frozen, every B slot can finish given its remaining
        # drops and evidence. An empty B with positive quota can start too.
        if qb:
            b = list(state[2:])
            for i in range(2):
                for a in (3, 4, 5, 6):
                    b[i] = oracle(b[i], a, True, sum(map(bool, b)), qb)
            require(b == [0, 0] and oracle(0, 1, True, 0, qb) == 1, state)
    sizes = (1, 11, 36)
    require(len(seen) == sizes[qa] * sizes[qb], (qa, qb))
    return len(seen), attempts


def editor():
    # A has no evidence. B executes one complete private cycle.
    marks = [frozenset(["start"])]
    pairs = list(product((3, 2, 1, 4), (0, 1, 4, 5, 6)))
    names = {3: "shared_A", 2: "borrower", 1: "sponsor", 4: "held_A"}
    labels = {0: "free_B", 1: "live_B", 4: "pending_B", 5: "clearing_B", 6: "done_B"}
    marks.extend(frozenset([names[x], labels[y]]) for x, y in pairs)
    marks.append(frozenset(["observed"]))
    rows = [{"reserve": 1}]
    for x, y in pairs:
        row = {}
        for event, label in [(3, "drop_owner" if x == 3 else "last_owner"),
                             (4, "drop_guest" if x == 3 else "last_guest")]:
            n = oracle(x, event, True, 1, 1)
            if n != x:
                row[label] = 1 + pairs.index((n, y))
        if y != 6:
            event, label = {0: (1, "open_B"), 1: (3, "close_B"),
                            4: (5, "scrub_B"), 5: (6, "confirm_B")}[y]
            n = oracle(y, event, True, int(bool(y)), 1)
            row[label] = 1 + pairs.index((x, n or 6))
        if not row:
            require((x, y) == (4, 6), (x, y))
            row["observe"] = len(marks)-1
        rows.append(row)
    rows.append({})
    check_editor_net(MODEL.parent / "graph-editor" / MODEL.name, marks,
                     rows.__getitem__, "start", {"observe"})


def main():
    check(MODEL, 8)
    editor()
    probes = set()
    totals = [explore(probes, a, b) for a, b in product(range(3), repeat=2)]
    # Same physical budget of two slots. With a single unrestricted pool
    # A holds both charges indefinitely. Partitioning 1+1 denies A's second
    # admission and leaves one slot for B.
    for pooled in (True, False):
        slots = [0, 0, 0]
        trace = []
        for i, event in [(0, 1), (0, 3), (1, 1), (1, 3), (2, 1)]:
            account = slots if pooled else slots[:2] if i < 2 else slots[2:]
            args = (slots[i], event, True, sum(map(bool, account)), 2 if pooled else 1)
            slots[i] = oracle(*args)
            trace.append(f"{call('tq_next', *args)} = {slots[i]}")
        require(slots == ([4, 4, 0] if pooled else [4, 0, 1]), slots)
        probes.add(" ∧ ".join(trace))
    # Use the actual FM15.04 fully invalidated fixture. Vary only the
    # protected last-reference decision and check the scrub successor.
    bridge = []
    for s in range(6):
        args = (42,9,4096,2,17,18,False,3,False,3,102,False,False,203,True,True,True,True,
                102,102,42,17,9,4096,0,9,2,True,42,17,9,4096,0,0,
                *([False]*7), f"tq_unshared({s})", False,False,False,
                4,17,18,False,3,False,3,102,False,False,203,9,4096,1,True,True,True,True)
        bridge.append(("" if s == 4 else "¬") + call("rc_step", *args))
    faults = [
        ("TQ01", "used < cap", "used ≤ cap"),
        ("TQ02", "s = 5 then 0", "s = 4 then 0"),
        ("TQ03", "s = 3 then 2", "s = 3 then 4"),
        ("TQ03", "s = 3 then 1", "s = 3 then 4"),
        ("TQ04", "a = 3 ∧ s = 1", "a = 3 ∧ s = 2"),
        ("TQ05", "unshared(s : ℤ) = s = 4", "unshared(s : ℤ) = s ≥ 3"),
        ("TQ06", "if ¬ok", "if false"),
        ("TQ08", "used < cap", "used + 1 < cap"),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "probe.kleis"
        def run(imports, tests):
            path.write_text(imports + "".join(
                f'example "case {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(tests)))
            check(path, len(tests))
        header = f'import "{MODEL}"\n'
        run(header, sorted(probes))
        run(header + f'import "{RC["MODEL"]}"\n', bridge)
        rules, laws = MODEL.read_text().split('example "TQ01', 1)
        for law, old, new in faults:
            require(rules.count(old) == 1, old)
            path.write_text(rules.replace(old, new) + 'example "TQ01' + laws)
            check(path, 8, mutation=law)
    print(f"FM15.05: 8 obligations, 9 profiles, {sum(n for n,_ in totals)} states, "
          f"{sum(n for _,n in totals)} attempts, {len(probes)} probes, "
          f"{len(bridge)} reclamation checks, {len(faults)} mutations detected")


if __name__ == "__main__":
    main()

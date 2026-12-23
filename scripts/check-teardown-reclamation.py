"""FM15.04. Differential evidence checks and an editor view of reclamation."""
from dataclasses import astuple, replace
from itertools import product
from pathlib import Path
import runpy
import shutil
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_reclamation.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name
AUTH = runpy.run_path(str(ROOT / "scripts/check-teardown-authority.py"))
LIFE, Record, CONFIG = (AUTH[k] for k in ("LIFE", "Record", "CONFIG"))
call, check, require = (AUTH[k] for k in ("call", "check", "require"))
# opcodes 12 and 13 are independent invalidation receipts. Each is
# scoped to the original lifetime and endpoint, with ticket zero.
Event = AUTH["IDENTITY"]["Event"]
FIELDS = "blocked queues posted downstream visible domain invalidated unshared zero init tag".split()
FINAL = {"queues", "posted", "downstream", "visible"}
NEED = {6: FINAL, 7: FINAL, 8: FINAL | {"blocked", "domain"}, 9: {"unshared"},
        10: {"zero", "init", "tag", "visible"}, 12: {"invalidated"}, 13: {"invalidated"}}
QUIET = (2, False, False, False, False)


def edges(state):
    p, c, d, h, j = state
    if p == 5:
        return {11: (0, False, False, False, False)}
    if p == 2 and not (c or d):
        if h and j:
            return {9: (4, False, False, True, True)}
        row = {}
        if not h:
            row[12] = (2, False, False, True, j)
        if not j:
            row[13] = (2, False, False, h, True)
        return row
    return {op: (*dest, h, j) for op, dest in LIFE["edges"]((p, c, d)).items()}


def verify_editor():
    marks = [frozenset(names.split()) for names in (
        "quarantine", "quiet", "cpu_pending dma_pending", "cpu_clear dma_pending",
        "cpu_pending dma_clear", "cpu_clear dma_clear", "scrubbing", "released", "observed")]
    # Fanout records two obligations without changing the underlying
    # quiet state. Observe is outside the contract, as is fresh allocation.
    labels = {7: "late_final", 8: "isolate_dma", 12: "invalidate_cpu",
              13: "invalidate_dma", 9: "authorize", 10: "confirm"}
    states = [(3, False, True, False, False), QUIET, QUIET,
              (*QUIET[:3], True, False), (*QUIET[:3], False, True),
              (*QUIET[:3], True, True), (4, False, False, True, True),
              (5, False, False, True, True)]
    rows = [{labels[a]: states.index(t) for a, t in edges(s).items() if a != 11} for s in states]
    rows[1] = {"fanout": 2}
    rows[7] = {"observe": 8}
    rows.append({})
    check_editor_net(GRAPH, marks, rows.__getitem__, "quarantine", {"observe"})
    # Withhold responders, checking the exact point of lost availability.
    for missing, stuck in [({7, 8}, 0), ({12}, 4), ({13}, 3), ({9}, 5), ({10}, 6)]:
        reached = {states[0]}
        todo = [states[0]]
        for s in todo:
            for a, target in edges(s).items():
                if a not in missing and target not in reached:
                    reached.add(target)
                    todo.append(target)
        require(states[7] not in reached and
                {s for s in reached if not edges(s).keys() - missing} == {states[stuck]}, missing)


def cases():
    tests, actions = [], set()
    start = (0, False, False, False, False)
    todo, seen = [start], {start}
    for state in todo:
        p, c, d, h, j = state
        s = Record(p, 17, 17 if p == 0 else 18, c, 3, d, 3)
        owner = AUTH["CONTROLLER"] if p in (2, 3, 4) else 0
        row = edges(state)
        for op in range(1, 14):
            ev = (Event(op, 4, True, CONFIG[0], 17, CONFIG[1], CONFIG[2], op-11, 0)
                  if op >= 12 else AUTH["message"](s, op))
            who = 100 + ev.role
            key = AUTH["Credential"](who, who, ev.obj, ev.gen, ev.epoch, ev.extent, ev.port)
            pre = (*CONFIG, *astuple(s), owner, p == 0, p == 0, 0 if p == 5 else 203,
                   h, j, p != 5, p != 5)
            needed = NEED.get(op, set())

            def request(flags, msg=ev, cred=key):
                return (*pre, *astuple(cred), *astuple(msg), *(f in flags for f in FIELDS))

            def reject(args):
                prefix = call("rc_step", *args)[:-1]
                tests.append("∀(p : ℤ). ∀(g : ℤ). ∀(v : ℤ). ∀(c : Bool). ∀(ct : ℤ). "
                             "∀(d : Bool). ∀(dt : ℤ). ∀(owner : ℤ). ∀(rd : Bool). ∀(wr : Bool). "
                             "∀(x : ℤ). ∀(e : ℤ). ∀(b : ℤ). ∀(r : ℤ). ∀(h : Bool). ∀(j : Bool). "
                             "∀(i : Bool). ∀(t : Bool). ¬" + prefix +
                             ",p,g,v,c,ct,d,dt,owner,rd,wr,x,e,b,r,h,j,i,t)")

            if op not in row:
                reject(request(FIELDS))
                continue
            actions.add(op)
            target = row[op]
            if target not in seen:
                seen.add(target)
                todo.append(target)
            np, nc, nd, nh, nj = target
            n = (Record(original=19, public=19) if op == 11 else
                 replace(s, phase=np, public=18 if op == 3 else s.public,
                         cpu=nc, dma=nd, ct=3+(op == 1), dt=3+(op == 2)))
            clean = op in (10, 11)
            post = (*astuple(n), AUTH["CONTROLLER"] if np in (2, 3, 4) else 0,
                    np == 0 and not clean, np == 0 and not clean, 0 if clean else 203,
                    *CONFIG[1:], 2 if op == 10 else 1, nh, nj, not clean, not clean)
            tests.append(call("rc_step", *request(needed), *post))
            # Even with every unrelated signal set, missing one required
            # condition must preclude every successor.
            for flag in sorted(needed):
                reject(request(set(FIELDS) - {flag}))
            if ev.proof:
                reject(request(FIELDS, replace(ev, proof=False)))
            if op >= 12:
                for field in ("obj", "gen", "epoch", "extent", "port", "ticket", "role"):
                    reject(request(FIELDS, replace(ev, **{field: getattr(ev, field)+1})))
                for field in ("actor", "generation", "port"):
                    reject(request(FIELDS, cred=replace(key, **{field: getattr(key, field)+1})))
    require(len(seen) == 20 and actions == set(range(1, 14)), (len(seen), actions))
    # Independently enumerate the complete isolation evidence truth table.
    for bits in product((False, True), repeat=6):
        for ack in (2, 3):
            expr = call("rc_fenced", 8, 3, ack, *bits)
            tests.append(expr if all(bits) and ack == 3 else "¬" + expr)
    return tests


def main():
    verify_editor()
    check(MODEL, 9)
    tests = cases()
    # Mutate individual rules, leaving the theorem statements unchanged.
    faults = [
        ("RC04", "domain ∧ mr_isolated", "true ∧ mr_isolated"),
        ("RC05", "proof ∧ invalidated", "proof"),
        ("RC05", "op = 12 ∧ port = 1 ∧ ¬h", "op = 12 ∧ port = 1"),
        ("RC05", "op = 13 ∧ port = 2 ∧ ¬j", "op = 13 ∧ port = 2"),
        ("RC05", "sg = g ∧", "true ∧"),
        ("RC05", "role = 4 ∧ proof", "role = 2 ∧ proof"),
        ("RC08", "op ≠ 11 ∧ (h", "true ∧ (h"),
        ("RC09", "no = owner ∧", "no = actor ∧"),
        ("RC07", "nt = (tag ∧ op ≠ 10)", "nt = tag"),
        ("RC07", "ni = (init ∧ op ≠ 10)", "ni = init"),
    ]
    for law, guard in [("RC03", "queues ∧ posted ∧ downstream ∧ visible"),
                       ("RC06", "h ∧ j ∧ unshared"),
                       ("RC07", "zero ∧ clear_i ∧ clear_t ∧ visible")]:
        terms = guard.split(" ∧ ")
        for term in terms:
            faults.append((law, guard, " ∧ ".join(x for x in terms if x != term)))
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        for name in ("teardown_lifecycle", "teardown_identity", "teardown_authority",
                     "migration_recovery", MODEL.stem):
            shutil.copy(MODEL.with_name(name + ".kleis"), folder)
        probe = folder / "checks.kleis"
        for i in range(0, len(tests), 180):
            group = tests[i:i+180]
            probe.write_text(f'import "{MODEL.name}"\n' + "".join(
                f'example "case {i+j}" {{ assert({expr}) }}\n' for j, expr in enumerate(group)))
            check(probe, len(group))
        theory = folder / MODEL.name
        rules, laws = MODEL.read_text().split('example "RC01', 1)
        for law, old, new in faults:
            require(rules.count(old) == 1, old)
            theory.write_text(rules.replace(old, new) + 'example "RC01' + laws)
            check(theory, 9, mutation=law)
            print(f"{law} caught mutation of {old}")
        shutil.copy(MODEL, theory)
        lifecycle = folder / "teardown_lifecycle.kleis"
        old = "role = 5 ∧ proof ∧ p = 4"
        require(lifecycle.read_text().count(old) == 1, old)
        lifecycle.write_text(lifecycle.read_text().replace(old, "role = 5 ∧ p = 4"))
        check(theory, 9, mutation="RC07")
        shutil.copy(MODEL.with_name(lifecycle.name), lifecycle)
        parent = folder / "migration_recovery.kleis"
        rules, laws = parent.read_text().split('example "MR01', 1)
        for flag in ("blocked", "queues", "posted", "downstream", "visible"):
            term = " ∧ " + flag
            require(rules.count(term) == 1, flag)
            parent.write_text(rules.replace(term, "") + 'example "MR01' + laws)
            check(theory, 9, mutation="RC04")
            print(f"RC04 caught missing {flag}")
    print(f"FM15.04: 9 obligations, 20 control states, 13 actions, {len(tests)} probes, "
          f"{len(faults)+6} mutations detected")


if __name__ == "__main__":
    main()

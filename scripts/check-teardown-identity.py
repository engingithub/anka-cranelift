"""FM15.02. Exercise retained records and counter boundaries against Kleis."""
from dataclasses import astuple, dataclass, replace
from pathlib import Path
import runpy
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_identity.kleis"
BASE = runpy.run_path(str(ROOT / "scripts/check-teardown-lifecycle.py"))
call, check, require = (BASE[key] for key in ("call", "check", "require"))
MAX = 2**64 - 1
# Keep the physical location and placement epoch identical across reuse.
CONFIG = (42, 9, 4096)


@dataclass(frozen=True)
class Record:
    phase: int = 0
    original: int = 17
    public: int = 17
    cpu: bool = False
    ct: int = 0
    dma: bool = False
    dt: int = 0


@dataclass(frozen=True)
class Event:
    op: int
    role: int
    proof: bool
    obj: int
    gen: int
    epoch: int
    extent: int
    port: int
    ticket: int


def message(s, op):
    role, proof = (7, True) if op == 11 else BASE["AUTH"][op]
    port = 1 if op in (1, 6) else 2 if op in (2, 7, 8) else 0
    last = (0, s.ct, s.dt)[port]
    return Event(op, role, proof, CONFIG[0], s.original, *CONFIG[1:], port,
                 last + int(op in (1, 2)))


def cases():
    tests, covered = [], set()

    def reject(s, event):
        # Quantify every successor. A rejected event cannot slip through
        # with an unexpected frame or different public generation.
        prefix = call("ti_step", *CONFIG, *astuple(s), *astuple(event))[:-1]
        tests.append("∀(p : ℤ). ∀(g : ℤ). ∀(v : ℤ). ∀(c : Bool). ∀(ct : ℤ). "
                     "∀(d : Bool). ∀(dt : ℤ). ¬" + prefix + ",p,g,v,c,ct,d,dt)")

    def take(s, op, **changes):
        e = message(s, op)
        n = replace(s, **changes)
        before, after = astuple(s), astuple(n)
        tests.append(" ∧ ".join((call("ti_inv", *CONFIG, *before),
                                  call("ti_step", *CONFIG, *before, *astuple(e), *after),
                                  call("ti_inv", *CONFIG, *after))))
        covered.add(op)
        return n

    # Exercise every reachable FM15.01 edge, with each identity field
    # independently corrupted. Both slots use the same numeric ticket.
    states, _ = BASE["reachable"](BASE["START"])
    for p, cpu, dma in states:
        s = Record(p, 17, 17 if not p else 18, cpu, 3, dma, 3)
        row = BASE["edges"]((p, cpu, dma))
        for op in range(1, 12):
            e = message(s, op)
            if op == 11 and p == 5:
                take(s, op, phase=0, original=19, public=19, ct=0, dt=0)
            elif op in row:
                phase, c, d = row[op]
                take(s, op, phase=phase, cpu=c, dma=d, ct=3+(op == 1), dt=3+(op == 2),
                     public=18 if op == 3 else s.public)
            else:
                reject(s, e)
                continue
            for field in ("obj", "gen", "epoch", "extent", "ticket", "role"):
                reject(s, replace(e, **{field: getattr(e, field)+1}))
            reject(s, replace(e, port=2 if e.port == 1 else 1))
            if e.proof:
                reject(s, replace(e, proof=False))

    # Execute the same sequence with either port retiring first. Retain
    # real old messages for replay rather than constructing an invalid ID.
    for first in (6, 7):
        second = 13-first
        s = take(take(Record(), 1, cpu=True, ct=1), 2, dma=True, dt=1)
        old = {op: message(s, op) for op in range(1, 12)}
        s = take(s, 3, phase=1, public=18)
        for op in (first, second):
            reject(s, replace(old[op], gen=18))
            s = take(s, op, **{"cpu" if op == 6 else "dma": False})
            reject(s, old[op])
        s = take(take(take(s, 4, phase=2), 9, phase=4), 10, phase=5)
        s = take(s, 11, phase=0, original=19, public=19, ct=0, dt=0)
        reject(s, old[3])
        s = take(take(s, 1, cpu=True, ct=1), 2, dma=True, dt=1)
        for op in (6, 7):
            reject(s, old[op])
        s = take(s, 3, phase=1, public=20)
        reject(s, old[4])
        s = take(take(s, 4, phase=2), 5, phase=3)
        reject(s, old[8])
        s = take(s, 8, dma=False)
        reject(s, message(s, 8))
        s = take(s, 6, phase=2, cpu=False)
        reject(s, old[9])
        s = take(s, 9, phase=4)
        reject(s, old[10])
        s = take(s, 10, phase=5)
        reject(s, old[11])

    # Reissue without a generation change. Reject the first ticket while
    # a second operation is actually outstanding in the same slot.
    for issue, final, slot, counter in ((1, 6, "cpu", "ct"), (2, 7, "dma", "dt")):
        s = take(Record(), issue, **{slot: True, counter: 1})
        old_final = message(s, final)
        s = take(s, final, **{slot: False})
        s = take(s, issue, **{slot: True, counter: 2})
        reject(s, old_final)

    for gen in (0, MAX-2, MAX-1, MAX):
        s = Record(original=gen, public=gen, ct=MAX-1, dt=MAX-1)
        s = take(take(s, 1, cpu=True, ct=MAX), 2, dma=True, dt=MAX)
        idle = take(take(s, 6, cpu=False), 7, dma=False)
        for op in (1, 2):
            for t in (0, 1, MAX, MAX+1):
                reject(idle, replace(message(idle, op), ticket=t))
        s = take(s, 3, phase=1, public=min(gen+1, MAX))
        s = take(take(s, 4, phase=2), 5, phase=3)
        s = take(take(s, 8, dma=False), 6, phase=2, cpu=False)
        s = take(take(s, 9, phase=4), 10, phase=5)
        if gen >= MAX-1:
            reject(s, message(s, 11))
        else:
            take(s, 11, phase=0, original=gen+2, public=gen+2, ct=0, dt=0)
    require(covered == set(range(1, 12)), covered)
    return tests


def main():
    check(MODEL, 8)
    tests = cases()
    faults = [
        ("TI03", "so = o ∧", "true ∧"),
        ("TI03", "sg = g ∧", "true ∧"),
        ("TI03", "se = e ∧", "true ∧"),
        ("TI03", "sb = b ∧", "true ∧"),
        ("TI03", "port = 2 ∧ t = dt", "port = 1 ∧ t = dt"),
        ("TI05", "port = 1 ∧ t = ct", "port = 1"),
        ("TI05", "port = 2 ∧ t = dt", "port = 2"),
        ("TI04", "∧ ng = g ∧", "∧ ng = (if op = 3 then v+1 else g) ∧"),
        ("TI04", "then t else dt", "then t else if op = 3 then 0 else dt"),
        ("TI06", "then t else ct", "then t else 0"),
        ("TI02", "ti_room(dt) ∧", "true ∧"),
        ("TI02", "proof ∧ ti_room(v)", "proof"),
        ("TI07", "ng = v+1", "ng = g"),
        ("TI07", "role = 7 ∧ proof", "role = 6 ∧ proof"),
        ("TI08", "else td_step(", "else (op ≠ 3 ∨ ti_room(v)) ∧ td_step("),
        ("TI08", "ti_scope(o,e,b,g,ct,dt,op", "ti_scope(o,e,b,v,ct,dt,op"),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copy(MODEL.with_name("teardown_lifecycle.kleis"), tmp)
        theory = Path(tmp) / MODEL.name
        source = MODEL.read_text()
        theory.write_text(source)
        probe = Path(tmp) / "identity_probes.kleis"
        for i in range(0, len(tests), 200):
            group = tests[i:i+200]
            probe.write_text(f'import "{MODEL.name}"\n' + "".join(
                f'example "identity {i+j}" {{ assert({expr}) }}\n' for j, expr in enumerate(group)))
            check(probe, len(group))
        rules, laws = source.split('example "TI01', 1)
        for law, before, after in faults:
            require(rules.count(before) == 1, before)
            theory.write_text(rules.replace(before, after) + 'example "TI01' + laws)
            check(theory, 8, mutation=law)
            print(f"{law} caught mutation of {before}")
    print(f"FM15.02: 8 obligations, 11 actions, {len(tests)} probes, {len(faults)} mutations detected")


if __name__ == "__main__":
    main()

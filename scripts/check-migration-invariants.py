"""FM14.01–06. Replay transitions and check migration safety proofs."""
from dataclasses import astuple, dataclass, fields, replace
from pathlib import Path
import runpy
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/fabric_migration_invariants.kleis"
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]
MAX = 2**64 - 1


@dataclass(frozen=True)
class State:
    phase: int = 0
    reverse: bool = False
    epoch: int = 7
    attempt: int = 0
    live: bool = True
    cpu: int = 0
    ct: int = 0
    dma: int = 0
    dt: int = 0
    prefix: int = 0
    cpu_ack: bool = False
    dma_ack: bool = False
    src: int = 42
    src_init: bool = True
    src_tag: bool = True
    dst: int = 0
    dst_init: bool = False
    dst_tag: bool = False


def call(name, *args):
    return name + "(" + ",".join(str(a).lower() for a in args) + ")"


def cases():
    tests = []
    witnesses = {}

    def expect(expr, valid=True):
        tests.append(expr if valid else f"¬({expr})")

    def initial(s, valid=True, i=7, base=8):
        expect(call("fi_initial", 1, 2, 512, 0, base, 16, i, *astuple(s)), valid)
        return s

    def take(s, op, *, ticket=None, value=-1, ok=True, oid=1, gen=2,
             event_epoch=None, reject=False, i=7, **changes):
        # Expected changes are specified by the caller. Unmentioned fields
        # must retain their values, including history across notifications.
        event = (op, oid, gen, s.epoch if event_epoch is None else event_epoch,
                 s.attempt if ticket is None else ticket, value, ok)
        before = astuple(s)
        if reject:
            expect(call("fi_enabled", 1, 2, s.phase, *before[2:12], *event), False)
            return s
        after = replace(s, **changes)
        step = call("fi_step", 1, 2, i, *before, *event, *astuple(after))
        expect(step)
        # Require a concrete satisfying antecedent for each action in all induction checks.
        # This supplements the universal proof without constraining it.
        inv = call("own_inv", s.phase, s.cpu, s.dma, s.cpu_ack, s.dma_ack, *before[12:])
        pins = call("pin_inv", s.phase, s.epoch, s.cpu, s.ct, s.dma, s.dt)
        image = call("image_inv", i, s.phase, s.cpu, s.dma, s.prefix, *before[12:])
        identity = call("id_inv", 1, 2, 512, 0, 8, 16, i, s.phase, s.epoch, s.attempt,
                        s.cpu_ack, s.dma_ack)
        outcome = call("out_inv", s.phase, s.attempt, s.cpu, s.dma, s.cpu_ack, s.dma_ack)
        premises = (inv, pins, image, identity, outcome)
        witnesses.setdefault(op, tuple(f"{premise} ∧ {step}" for premise in premises))
        return after

    # Independent resource table in phase order. The rows are source,
    # candidate, engine, reserved cleanup capacity, recovery and outcome.
    for p, (src, dst, engine, credit, recovery, outcome) in enumerate((
        (1, 0, False, False, False, 0), (1, 2, False, True, False, 0),
        (1, 2, True, True, False, 0), (1, 2, False, True, False, 0),
        (2, 1, False, True, False, 0), (4, 1, False, True, False, 0),
        (1, 4, False, True, False, 0), (0, 1, False, False, False, 1),
        (1, 0, False, False, False, 2), (1, 3, False, True, True, 0),
        (1, 3, True, True, True, 0), (1, 2, False, True, False, 0),
        (3, 1, False, True, True, 0),
    )):
        expect(call("fi_extent", p, True) + f" = {src}")
        expect(call("fi_extent", p, False) + f" = {dst}")
        expect(call("fi_engine", p), engine)
        expect(call("fi_credit", p), credit)
        expect(call("fi_recovery", p), recovery)
        expect(call("fi_outcome", p) + f" = {outcome}")

    start = initial(State())
    for changes in (dict(phase=1), dict(ct=-1), dict(dt=MAX+1), dict(epoch=MAX+1),
                    dict(attempt=-1), dict(src=256), dict(src_init=False),
                    dict(dst_init=True), dict(prefix=1), dict(dma_ack=True)):
        initial(replace(start, **changes), False)
    initial(start, False, i=8)
    initial(start, False, base=MAX-6)
    initial(start, False, base=4)
    for kw in (dict(oid=2), dict(gen=3), dict(event_epoch=6), dict(ok=False)):
        take(start, 10, ticket=1, reject=True, **kw)
    for op in (0, 30):
        take(start, op, reject=True)
    take(initial(State(ct=MAX)), 1, ticket=MAX+1, reject=True)
    take(initial(State(attempt=MAX)), 10, ticket=MAX+1, reject=True)
    revoked = take(start, 29, live=False)
    take(revoked, 10, ticket=1, reject=True)

    def close(s):
        return take(s, 10, ticket=s.attempt+1, phase=1, attempt=s.attempt+1)

    def copy(s):
        return take(take(close(s), 11, phase=11), 14, phase=2)

    def stage(s):
        full = take(s, 16, value=8, prefix=8, dst=s.src,
                    dst_init=s.src_init, dst_tag=s.src_tag)
        return take(full, 17, phase=3)

    def abort(s):
        cleaned = take(s, 27, phase=8, dst=0, dst_init=False, dst_tag=False)
        return take(cleaned, 28, phase=0, prefix=0)

    def commit(s, fault=False, revoke=False):
        published = take(s, 21, phase=4, epoch=s.epoch+1)
        if revoke:
            published = take(published, 29, event_epoch=s.epoch, live=False)
        if fault:
            published = take(published, 25, phase=12)
        first, second = (24, 23) if fault else (23, 24)
        for ack in (first, second):
            take(published, 26, reject=True)
            take(published, ack, ticket=s.attempt-1, reject=True)
            published = take(published, ack, **{"cpu_ack" if ack == 23 else "dma_ack": True})
            take(published, ack, reject=True)
        take(published, 22, reject=True)
        scrub = take(published, 26, phase=5)
        take(scrub, 27, ok=False, reject=True)
        done = take(scrub, 27, phase=7, src=0, src_init=False, src_tag=False)
        opened = take(done, 28, phase=0, reverse=not s.reverse, src=s.dst,
                      src_init=s.dst_init, src_tag=s.dst_tag, dst=0, dst_init=False,
                      dst_tag=False, prefix=0, cpu_ack=False, dma_ack=False)
        take(opened, 28, reject=True)
        return opened

    # Both requests exist before closure. Test the frame by changing
    # exactly one field of an otherwise legal successor for each probe.
    cpu = take(start, 1, ticket=1, cpu=1, ct=1)
    both = take(cpu, 2, ticket=1, dma=1, dt=1)
    drain = close(both)
    for field in fields(State):
        prev = getattr(drain, field.name)
        bad = replace(drain, **{field.name: not prev if isinstance(prev, bool) else prev+1})
        expect(call("fi_step", 1, 2, 7, *astuple(both), 10, 1, 2, 7, 1, -1, True,
                    *astuple(bad)), False)
    replies = take(take(drain, 3, ticket=1, cpu=2), 4, ticket=1, dma=2)
    take(replies, 11, reject=True)
    take(replies, 6, ticket=1, ok=False, reject=True)
    take(replies, 5, ticket=1, value=256, reject=True)
    written = take(replies, 6, ticket=1, value=73, dma=0, src=73, src_tag=False)
    take(written, 2, ticket=2, reject=True)
    take(written, 11, reject=True)
    drained = take(written, 5, ticket=1, value=91, cpu=0, src=91)
    ready = take(drained, 11, phase=11)
    abort(take(ready, 15, phase=6))
    commit(stage(take(ready, 14, phase=2)))
    cancelled = take(take(both, 7, ticket=1, cpu=0), 8, ticket=1, dma=0)
    reused = take(cancelled, 1, ticket=2, cpu=1, ct=2)
    take(reused, 7, ticket=1, reject=True)
    timed = take(drain, 12, phase=9)
    take(timed, 13, reject=True)
    isolated = take(timed, 9, ticket=1, value=88, dma=0, src=88, src_tag=False)
    abort(take(take(isolated, 7, ticket=1, cpu=0), 13, phase=6))

    # A partial cell never acquires a tag. A timeout still permits an
    # outstanding engine to report progress but cannot authorize reuse.
    commit(stage(copy(initial(State(src_init=False, src_tag=False)))))
    copying = copy(start)
    half = take(copying, 16, value=4, prefix=4)
    for z in (3, 4, 9):
        take(half, 16, value=z, reject=True)
    take(half, 17, reject=True)
    abort(take(half, 18, phase=6))
    wait = take(half, 19, phase=10)
    late = take(wait, 16, value=8, prefix=8, dst=42, dst_init=True, dst_tag=True)
    for op in (17, 21, 27):
        take(late, op, reject=True)
    abort(take(late, 20, phase=6))
    for offset in range(8):
        for prefix in range(1, 9):
            seen = offset < prefix
            take(copying, 16, i=offset, value=prefix, prefix=prefix,
                 dst=42 if seen else 0, dst_init=seen, dst_tag=prefix == 8)

    staged = stage(half)
    take(staged, 21, ok=False, reject=True)
    abort(take(staged, 22, ok=False, phase=6))
    veto = take(staged, 29, live=False)
    take(veto, 21, reject=True)
    abort(take(veto, 22, phase=6))
    denied = commit(staged, revoke=True)
    take(denied, 1, ticket=1, reject=True)
    take(denied, 10, ticket=2, reject=True)
    back = commit(staged, fault=True)
    again = stage(copy(back))
    take(again, 21, ticket=1, reject=True)
    take(again, 21, event_epoch=7, reject=True)
    returned = commit(again)
    expect(call("fi_binding", returned.phase, returned.reverse, 0, 8) + " = 0")
    take(returned, 1, ticket=1, event_epoch=7, reject=True)
    last = commit(stage(copy(initial(State(epoch=MAX-1)))))
    exhausted = stage(copy(last))
    take(exhausted, 21, reject=True)
    abort(take(exhausted, 22, phase=6))
    # The two channels can share a numeric ticket. A reply, timeout or
    # revocation leaves both outstanding. Isolation is specific to DMA.
    pending = take(replies, 29, live=False)
    lost = take(pending, 12, phase=9)
    take(lost, 9, ticket=1, ok=False, reject=True)
    fenced = take(lost, 9, ticket=1, dma=0, value=0, src=0, src_tag=False)
    take(fenced, 9, ticket=1, reject=True)
    take(fenced, 13, reject=True)
    idle = take(fenced, 5, ticket=1, cpu=0)
    restored = abort(take(idle, 13, phase=6))
    take(restored, 2, ticket=2, reject=True)

    # Retire at A, move A -> B -> A, reuse both slots. Vary just one
    # identity component per rejection so no other mismatch masks a bug.
    only_dma = take(both, 7, ticket=1, cpu=0)
    at_a = take(only_dma, 8, ticket=1, dma=0)
    at_b = commit(stage(copy(at_a)))
    home = commit(stage(copy(at_b)))
    for port, counter, issue in (("cpu", "ct", 1), ("dma", "dt", 2)):
        def pin(s, number):
            return take(s, issue, ticket=number, **{port: 1, counter: number})

        pinned = pin(home, 2)
        for invalid in (dict(oid=2), dict(gen=1), dict(event_epoch=7), dict(ticket=1)):
            take(pinned, issue+2, reject=True, **{"ticket": 2, **invalid})
        take(pinned, issue+4, ticket=2, reject=True)
        take(pinned, issue+6, ticket=2, value=0, reject=True)
        reply = take(pinned, issue+2, ticket=2, **{port: 2})
        for op in (issue+2, issue+6):
            take(reply, op, ticket=2, reject=True)
        take(reply, issue+4, ticket=1, reject=True)
        retired = take(reply, issue+4, ticket=2, value=255, src=255,
                       src_tag=False, **{port: 0})
        take(retired, issue+4, ticket=2, reject=True)
        final = pin(initial(State(**{counter: MAX-1})), MAX)
        empty = take(final, issue+6, ticket=MAX, **{port: 0})
        for number in (0, 1, MAX, MAX+1):
            take(empty, issue, ticket=number, reject=True)

    # After rollback the epoch is unchanged. Only the attempt identifies
    # stale engine messages. After A -> B -> A the base is unchanged but
    # the epoch distinguishes an old translation from a fresh request.
    retry = copy(abort(take(copying, 18, phase=6)))
    for op in (16, 18, 19):
        take(retry, op, ticket=1, value=8, reject=True)
    next_move = stage(retry)
    take(next_move, 21, ticket=1, reject=True)
    second = take(next_move, 21, phase=4, epoch=8)
    for op in (23, 24):
        for invalid in (dict(oid=2), dict(gen=3), dict(ticket=1),
                        dict(event_epoch=7), dict(ok=False)):
            take(second, op, reject=True, **invalid)
    acked = take(second, 23, cpu_ack=True)
    contained = take(acked, 25, phase=12)
    take(contained, 23, reject=True)
    take(contained, 24, dma_ack=True)
    for invalid in (dict(oid=2), dict(gen=3)):
        take(home, 29, event_epoch=7, reject=True, **invalid)
    revoked_home = take(home, 29, event_epoch=7, live=False)
    for op in (1, 2, 10):
        take(revoked_home, op, ticket=home.attempt+1 if op == 10 else 2, reject=True)
    # Exhausting the attempt namespace blocks new moves, not cleanup or
    # ordinary access. A successful last move consumes the last epoch too.
    limit = commit(stage(copy(initial(State(attempt=MAX-1, epoch=MAX-1)))))
    for number in (0, 1, MAX, MAX+1):
        take(limit, 10, ticket=number, reject=True)
    take(limit, 1, ticket=1, cpu=1, ct=1)

    # Revoke while either result awaits notification. The consumed ID
    # cannot be replayed, including during another abort at the same epoch.
    for pending_state in (
        take(take(late, 20, phase=6), 27, phase=8, dst=0, dst_init=False, dst_tag=False),
        take(take(take(contained, 24, dma_ack=True), 26, phase=5),
             27, phase=7, src=0, src_init=False, src_tag=False),
    ):
        for invalid in (dict(oid=2), dict(gen=3), dict(event_epoch=6),
                        dict(ticket=pending_state.attempt-1)):
            take(pending_state, 28, reject=True, **invalid)
        held = take(pending_state, 29, live=False)
        take(held, 27, reject=True)
        take(held, 10, ticket=held.attempt+1, reject=True)
        idle_result = take(held, 28, ok=False, phase=0, prefix=0, reverse=held.phase == 7,
                           src=42, src_init=True, src_tag=True, dst=0, dst_init=False,
                           dst_tag=False, cpu_ack=False, dma_ack=False)
        take(idle_result, 28, reject=True)
    another_abort = take(take(retry, 18, phase=6), 27, phase=8)
    take(another_abort, 28, ticket=1, reject=True)
    take(another_abort, 28, phase=0)
    for quarantined in (timed, wait, contained):
        for op in (21, 27, 28):
            take(quarantined, op, reject=True)

    if set(witnesses) != set(range(1, 30)):
        raise ValueError(f"Missing action witnesses: {set(range(1, 30)) - set(witnesses)}")
    return tests, witnesses


# Change only the underlying contract in disposable copies. The proof
# stays identical. Each mutation has to disprove its designated theorem.
MUTATIONS = (
    ("overlap U", "fabric_migration_state", "MO03",
     "ms_apart(b,u,n)", "true"),
    ("wrap at the exclusive end", "fabric_migration_state", "MO03",
     "ms_u64(b+n)", "true"),
    ("dirty initial spare", "fabric_migration_invariants", "MO01",
     "y = 0 ∧ ¬yi ∧ ¬yt", "¬yi ∧ ¬yt"),
    ("second live owner", "fabric_migration_invariants", "MO02",
     "if source ≠ fi_published(p) then 1", "if p = 1 ∨ source ≠ fi_published(p) then 1"),
    ("quarantine release", "fabric_migration_invariants", "MO02",
     "else if ¬fi_credit(p) then 0", "else if p = 10 ∨ ¬fi_credit(p) then 0"),
    ("swapped binding", "fabric_migration_invariants", "MO04",
     "if fi_published(p) then (if r then a else b)", "if fi_published(p) then (if r then b else a)"),
    ("capture with DMA outstanding", "fabric_migration_invariants", "MO02",
     "fm_quiet(c ≠ 0,d ≠ 0)", "c = 0"),
    ("missing DMA invalidation", "fabric_migration_invariants", "MO02",
     "mp_scrub_a(4,h,j,ok)", "mp_scrub_a(4,h,true,ok)"),
    ("unfenced late completion", "fabric_migration_invariants", "MO02",
     "op = 20 then p = 10 ∧ ok", "op = 20 then p = 10"),
    ("lost scrub confirmation", "fabric_migration_invariants", "MO02",
     "op = 27 then (p = 5 ∨ p = 6) ∧ ok", "op = 27 then (p = 5 ∨ p = 6)"),
    ("residual source tag", "fabric_migration_invariants", "MO02",
     "xt ∧ ¬fi_effect(op,z) ∧ ¬(op = 27 ∧ p = 5)", "xt ∧ ¬fi_effect(op,z)"),
    ("residual candidate data", "fabric_migration_invariants", "MO02",
     "ny = (if op = 28 ∨ (op = 27 ∧ p = 6) then 0", "ny = (if op = 28 then 0"),
    ("notification moves the binding", "fabric_migration_invariants", "MO02",
     "op = 28 ∧ p = 7 then ¬r else r", "op = 28 ∧ p = 7 then r else r"),
)


def check_ownership(folder, witnesses):
    proof = folder / "fabric_migration_ownership.kleis"
    shutil.copy(MODEL.with_name(proof.name), proof)
    check(proof, 8)

    coverage = folder / "ownership_coverage.kleis"
    coverage.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "enabled {op}" {{ assert({expr}) }}\n' for op, expr in sorted(witnesses.items())))
    check(coverage, len(witnesses))

    # Explicitly refute unsafe claims using the actual physical side.
    # These check the switch in both directions and the u64 end boundary.
    false = folder / "ownership_false.kleis"
    claims = [
        "fi_config(1,2,512,0,7,16,0)",
        "fi_config(1,2,512,0,8,15,7)",
        f"fi_config(1,2,512,0,{MAX-7},16,0)",
        "own_side(10,false,true) = 0",
        "own_side(12,true,true) = 0",
        "own_side(5,false,false) = 0",
        "own_side(6,true,false) = 0",
        "own_edge(4,false,7,false,false,27,true)",
        "own_edge(7,false,0,false,true,28,true)",
    ]
    false.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "unsafe {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(claims)))
    check(false, len(claims), negative=True)

    # Each selected side must be testable. Include exact adjacency and
    # the highest span whose exclusive end fits in an unsigned word.
    probes = [f"fi_config(1,2,512,0,{MAX-8},8,7)", "fi_config(1,2,512,16,8,0,0)"]
    for r in (False, True):
        for p in range(13):
            active_b = r != (p in (4, 5, 7, 12))
            probes.append(call("fi_binding", p, r, 16, 8) + f" = {8 if active_b else 16}")
            for side in (False, True):
                expected = 1 if side == active_b else (0, 2, 2, 2, 2, 4, 4, 0, 0, 3, 3, 2, 3)[p]
                probes.append(call("own_side", p, r, side) + f" = {expected}")
    table = folder / "ownership_table.kleis"
    table.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "physical {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(probes)))
    check(table, len(probes))

    check_mutations(folder, proof, 8, MUTATIONS)
    print(f"FM14.02: 8 obligations, {len(claims)} false claims rejected, "
          f"{len(witnesses)} enabled actions, {len(probes)} layout probes, {len(MUTATIONS)} mutations detected")


def check_mutations(folder, proof, count, mutations):
    for label, stem, theorem, old, new in mutations:
        path = folder / (stem + ".kleis")
        original = path.read_text()
        if original.count(old) != 1:
            raise ValueError(f"Expected a unique mutation site for {label}")
        try:
            path.write_text(original.replace(old, new))
            check(proof, count, mutation=theorem)
        finally:
            path.write_text(original)
        print(f"{theorem} detected {label}")


def check_pins(folder, witnesses):
    proof = folder / "fabric_migration_pins.kleis"
    shutil.copy(MODEL.with_name(proof.name), proof)
    check(proof, 7)
    coverage = folder / "pin_coverage.kleis"
    coverage.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "enabled {op}" {{ assert({expr}) }}\n' for op, expr in sorted(witnesses.items())))
    check(coverage, len(witnesses))

    faults = (
        ("hidden initial pin", 1, "c = 0 ∧ ms_u64(ct)", "c = 1 ∧ ms_u64(ct)"),
        ("admit after closure", 2, "fi_gate(p,live) ∧ s = 0", "live ∧ s = 0"),
        ("admit after revoke", 2, "fi_gate(p,live) ∧ s = 0", "p = 0 ∧ s = 0"),
        ("overwrite occupied slot", 2, "s = 0 ∧ ms_fresh(last)", "ms_fresh(last)"),
        ("ticket exhaustion", 2, "ms_fresh(last)", "ms_u64(last)"),
        ("wrong generation", 2, "g = sg ∧", "true ∧"),
        ("old epoch", 2, "op = 29 ∨ e = se", "true"),
        ("stale ticket", 2, "t = last ∧ t > 0", "t > 0"),
        ("reply retires", 2, "then 2 else 0)", "then 0 else 0)"),
        ("unconfirmed cancellation", 2, "ok ∧ s = 1 ∧ z = -1", "s = 1 ∧ z = -1"),
        ("unfenced write", 2, "ok ∧ (z = -1", "true ∧ (z = -1"),
        ("premature isolation", 2, "op = 9 ∧ p = 9", "op = 9"),
        ("wrong port", 2, "p,live,d,dt)", "p,live,c,ct)"),
        ("timeout drops DMA", 2, "else d) ∧", "else if op = 12 then 0 else d) ∧"),
        ("forget ticket", 2, "then t else ct)", "then t else 0)"),
        ("closure changes epoch", 3, "op = 21 then e+1", "op = 21 ∨ op = 10 then e+1"),
        ("lost isolation write", 4, "op = 6 ∨ op = 9) ∧ z", "op = 6) ∧ z"),
        ("reply changes tag", 4, "else xt ∧", "else op ≠ 3 ∧ xt ∧"),
        ("capture before drain", 5, "fm_quiet(c ≠ 0,d ≠ 0)", "true"),
        ("reopen revoked grant", 5, "live ∧ op ≠ 29", "op ≠ 29"),
        ("wrong source", 6, "else (if r then b else a)", "else (if r then a else b)"),
    )
    check_mutations(folder, proof, 7, [
        (label, MODEL.stem, f"MPin{number:02}", old, new) for label, number, old, new in faults])
    print(f"FM14.03: 7 obligations, {len(witnesses)} enabled actions, {len(faults)} mutations detected")


def check_copy(folder, witnesses):
    proof = folder / "fabric_migration_copy.kleis"
    shutil.copy(MODEL.with_name(proof.name), proof)
    check(proof, 7)
    coverage = folder / "copy_coverage.kleis"
    coverage.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "enabled {op}" {{ assert({expr}) }}\n' for op, expr in sorted(witnesses.items())))
    check(coverage, len(witnesses))

    # Cross every offset with every cumulative report. Build a consistent
    # predecessor independently, including a nonzero uninitialized byte.
    # A timed-out engine may finish but cannot make its candidate live.
    probes = []
    for phase in (2, 10):
        for init, tag in ((False, False), (True, False), (True, True)):
            for i in range(8):
                for end in range(1, 9):
                    start = end // 2
                    s = State(phase=phase, attempt=1, prefix=start, src=203,
                              src_init=init, src_tag=tag, dst=203 if i < start else 0,
                              dst_init=init and i < start)
                    n = replace(s, prefix=end, dst=203 if i < end else 0,
                                dst_init=init and i < end, dst_tag=tag and end == 8)
                    probes.append(call("fi_step", 1, 2, i, *astuple(s), 16, 1, 2, 7,
                                       1, end, True, *astuple(n)))
    probes.extend([f"ms_extent({MAX-8},8)", f"¬ms_extent({MAX-7},8)",
                   "ms_copy(7,8,203,0) = 203", "ms_copy(8,8,203,0) = 0"])
    table = folder / "copy_table.kleis"
    table.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "copy {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(probes)))
    check(table, len(probes))

    faults = (
        ("dirty start", 1, "y = 0 ∧ ¬yi ∧ ¬yt", "y = 1 ∧ ¬yi ∧ ¬yt"),
        ("lost payload", 2, "ms_copy(i,z,x,y)", "y"),
        ("initialize unwritten byte", 2, "i < z then xi", "i ≤ z then xi"),
        ("invent initialization", 2, "i < z then xi", "i < z then true"),
        ("drop tag", 2, "ms_cell(0,8,z,xt,xi)", "false"),
        ("forge tag", 2, "ms_cell(0,8,z,xt,xi)", "ms_cell(0,8,z,true,xi)"),
        ("report without progress", 3, "k < z ∧ z ≤ 8", "k ≤ z ∧ z ≤ 8"),
        ("oversized prefix", 3, "k < z ∧ z ≤ 8", "k < z ∧ z ≤ 9"),
        ("finish partial copy", 4, "p = 2 ∧ k = 8 ∧ ok", "p = 2 ∧ ok"),
        ("missing final fence", 4, "p = 2 ∧ k = 8 ∧ ok", "p = 2 ∧ k = 8"),
        ("publish after timeout", 4, "p = 3 ∧ live ∧ ok", "(p = 3 ∨ p = 10) ∧ live ∧ ok"),
        ("scrub live candidate", 5, "op = 27 ∧ p = 6) then 0", "op = 27 ∧ p = 5) then 0"),
        ("rotate wrong byte", 5, "p = 7 then y else", "p = 7 then x else"),
        ("lose initialization on notify", 5, "p = 7 then yi else", "p = 7 then false else"),
        ("lose tag on notify", 5, "p = 7 then yt else", "p = 7 then false else"),
    )
    changes = [(label, MODEL.stem, f"MC{number:02}", old, new)
               for label, number, old, new in faults]
    changes.extend([
        ("overflow end", "fabric_migration_state", "MC06", "ms_u64(b+n)", "true"),
        ("copy past prefix", "fabric_migration_state", "MC07", "i < prefix then", "i ≤ prefix then"),
        ("early tag", "fabric_migration_state", "MC07", "at+width ≤ prefix", "at+width ≤ prefix+1"),
    ])
    check_mutations(folder, proof, 7, changes)
    print(f"FM14.04: 7 obligations, {len(witnesses)} enabled actions, "
          f"{len(probes)} copy probes, {len(changes)} mutations detected")


def check_identity(folder, witnesses):
    proof = folder / "fabric_migration_identity.kleis"
    shutil.copy(MODEL.with_name(proof.name), proof)
    check(proof, 8)
    coverage = folder / "identity_coverage.kleis"
    coverage.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "enabled {op}" {{ assert({expr}) }}\n' for op, expr in sorted(witnesses.items())))
    check(coverage, len(witnesses))

    # Guest and physical bases can occur in either order. Exercise all
    # eight offsets and both orientations at the last legal guest span.
    probes = []
    for base in (0, MAX-8):
        for reverse in (False, True):
            for phase in range(13):
                active_b = reverse != (phase in (4, 5, 7, 12))
                for i in range(8):
                    physical = (16 if active_b else 8) + i
                    probes.append(call("id_translate", base+i, base, phase, reverse, 8, 16)
                                  + f" = {physical}")
    table = folder / "identity_table.kleis"
    table.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "translation {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(probes)))
    check(table, len(probes))

    faults = (
        ("unbounded starting epoch", 1, "p = 0 ∧ ms_u64(e)", "p = 0"),
        ("wrong object", 2, "o = so ∧", "true ∧"),
        ("wrong lifetime", 2, "g = sg ∧", "true ∧"),
        ("stale placement", 2, "op = 29 ∨ e = se", "true"),
        ("prior attempt", 2, "t ≠ m ∨ m = 0", "m = 0"),
        ("resurrect grant", 3, "live ∧ op ≠ 29", "op ≠ 29"),
        ("ignore revoked publication", 3, "p = 3 ∧ live ∧ ok", "p = 3 ∧ ok"),
        ("admit revoked mover", 3, "fi_gate(p,live) ∧ ok", "p = 0 ∧ ok"),
        ("reuse attempt", 4, "t = m+1", "t = m"),
        ("wrap attempt", 4, "ms_fresh(m)", "ms_u64(m)"),
        ("wrap placement", 4, "k = 8 ∧ ms_fresh(e)\n", "k = 8\n"),
        ("advance on abort", 4, "op = 21 then e+1", "op = 21 ∨ op = 22 then e+1"),
        ("lose epoch on notify", 4, "then e+1 else e", "then e+1 else if op = 28 then 0 else e"),
        ("second switch", 5, "op = 28 ∧ p = 7 then ¬r", "op = 28 ∧ p = 7 then r"),
        ("duplicate CPU receipt", 6, "ok ∧ ¬h", "ok"),
        ("untrusted DMA receipt", 6, "ok ∧ ¬j", "¬j"),
        ("forget receipt in containment", 6, "h ∨ op = 23", "(h ∧ op ≠ 25) ∨ op = 23"),
        ("placement-dependent revocation", 7, "op = 29 ∨ e = se", "e = se"),
        ("block revoked rollback", 8, "p = 3 ∧ ¬(live", "p = 3 ∧ live ∧ ¬(live"),
    )
    changes = [(label, MODEL.stem, f"MID{number:02}", old, new)
               for label, number, old, new in faults]
    check_mutations(folder, proof, 8, changes)
    print(f"FM14.05: 8 obligations, {len(witnesses)} enabled actions, "
          f"{len(probes)} address probes, {len(changes)} mutations detected")


def check_outcomes(folder, witnesses):
    proof = folder / "fabric_migration_outcomes.kleis"
    shutil.copy(MODEL.with_name(proof.name), proof)
    check(proof, 8)
    coverage = folder / "outcome_coverage.kleis"
    coverage.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "enabled {op}" {{ assert({expr}) }}\n' for op, expr in sorted(witnesses.items())))
    check(coverage, len(witnesses))

    # Keep the expected controller independent of the phase predicates.
    probes = []
    roles = ("idle", "mover", "mover", "mover", "mover", "scrub", "scrub",
             "pending", "pending", "rescue", "rescue", "mover", "rescue")
    for phase, expected in enumerate(roles):
        for role in ("mover", "rescue", "scrub", "pending"):
            probes.append(("" if expected == role else "¬") + call("out_" + role, phase))
        for attempt in (1, MAX):
            for ticket in (attempt-1, attempt, attempt+1):
                for live in (False, True):
                    enabled = expected == "pending" and ticket == attempt
                    probes.append(("" if enabled else "¬") + call(
                        "fi_enabled", 1, 2, phase, 7, attempt, live, 0, 0, 0, 0,
                        8, phase == 7, phase == 7, 28, 1, 2, 7, ticket, -1, False))
    table = folder / "outcome_table.kleis"
    table.write_text(f'import "{proof.name}"\n' + "".join(
        f'example "responsibility {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(probes)))
    check(table, len(probes))

    faults = (
        ("start with pending result", 1, "p = 0 ∧ ms_u64(e)", "p = 8 ∧ ms_u64(e)"),
        ("lose recovery owner", 2, "p = 9 ∨ p = 10 ∨ p = 12\ndefine fi_outcome",
         "p = 9 ∨ p = 10\ndefine fi_outcome"),
        ("release credit in quarantine", 2, "p ≠ 0 ∧ p ≠ 7 ∧ p ≠ 8", "p ≠ 0 ∧ p ≠ 7 ∧ p ≠ 8 ∧ p ≠ 10"),
        ("report success on abort", 2, "if p = 8 then 2", "if p = 8 then 1"),
        ("spurious recovery handoff", 3, "op = 11 then 11", "op = 11 then 9"),
        ("drop DMA at drain timeout", 3, "else d) ∧", "else if op = 12 then 0 else d) ∧"),
        ("discard copy custody", 3, "fi_engine(p : ℤ) = p = 2 ∨ p = 10", "fi_engine(p : ℤ) = p = 2"),
        ("abort with outstanding CPU", 3, "p = 9 ∧ c = 0 ∧ d = 0", "p = 9 ∧ d = 0"),
        ("skip late fence", 3, "op = 20 then p = 10 ∧ ok", "op = 20 then p = 10"),
        ("ignore DMA invalidation", 3, "mp_scrub_a(4,h,j,ok)", "mp_scrub_a(4,h,true,ok)"),
        ("rollback after publication", 4, "op = 25 then 12", "op = 25 then 6"),
        ("skip rollback after fenced failure", 4, "op = 18 ∨ op = 20", "op = 20"),
        ("release without confirmation", 5, "op = 27 then (p = 5 ∨ p = 6) ∧ ok",
         "op = 27 then (p = 5 ∨ p = 6)"),
        ("free candidate during scrub", 5, "p = 5 ∨ p = 6 then 4", "p = 5 ∨ p = 6 then 0"),
        ("change pending result on revoke", 6, "op = 28 then 0 else p",
         "op = 28 then 0 else if p = 7 then 8 else p"),
        ("notify stale attempt", 6, "t ≠ m ∨ m = 0", "m = 0"),
        ("repeat notification", 7, "op = 28 then 0 else p", "op = 28 then p else p"),
        ("reuse retired ID", 7, "t = m+1", "t = m"),
        ("suppress abort delivery", 8, "op = 28 ∧ (p = 7 ∨ p = 8)", "op = 28 ∧ p = 7"),
        ("suppress revoked delivery", 8, "op = 28 ∧ (p = 7 ∨ p = 8)", "op = 28 ∧ live ∧ (p = 7 ∨ p = 8)"),
    )
    changes = [(label, MODEL.stem, f"MOut{number:02}", old, new)
               for label, number, old, new in faults]
    check_mutations(folder, proof, 8, changes)
    print(f"FM14.06: 8 obligations, {len(witnesses)} enabled actions, "
          f"{len(probes)} role and notification probes, {len(changes)} mutations detected")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        # Detect a stale Kleis binary before trusting any u64 result.
        probe = folder / "boundary.kleis"
        probe.write_text('define choose(e : ℤ) = if e < 18446744073709551615 then 4 else 6\n'
                         'example "last increment" { assert(choose(18446744073709551614) = 4) }\n'
                         'example "no wrap" { assert(choose(18446744073709551615) = 6) }\n')
        check(probe, 2)
        check(MODEL, 8)
        check(MODEL.with_name("fabric_migration_invariants_false_witnesses.kleis"), 7, negative=True)
        for name in ("fabric_placement", "fabric_migration", "fabric_migration_state",
                     "migration_publish", MODEL.stem):
            shutil.copy(MODEL.with_name(name + ".kleis"), folder)
        tests, witnesses = cases()
        probe = folder / "steps.kleis"
        probe.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "step {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(tests)))
        check(probe, len(tests))
        print(f"FM14.01: 8 obligations, 7 false claims rejected, {len(tests)} probes, all 29 actions")
        for index, verify in enumerate((check_ownership, check_pins, check_copy, check_identity, check_outcomes)):
            verify(folder, {op: premises[index] for op, premises in witnesses.items()})


if __name__ == "__main__":
    main()

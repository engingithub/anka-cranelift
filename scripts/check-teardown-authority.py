"""FM15.03. Cross-check the protected credential boundary on every lifecycle edge."""
from dataclasses import astuple, dataclass, replace
from itertools import product
from pathlib import Path
import runpy
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_authority.kleis"
IDENTITY = runpy.run_path(str(ROOT / "scripts/check-teardown-identity.py"))
LIFE = IDENTITY["BASE"]
Record, message, CONFIG = (IDENTITY[k] for k in ("Record", "message", "CONFIG"))
call, check, require = (LIFE[k] for k in ("call", "check", "require"))
CONTROLLER = 102


@dataclass(frozen=True)
class Credential:
    actor: int
    holder: int
    obj: int
    generation: int
    epoch: int
    extent: int
    port: int


def cases():
    tests, covered = [], set()

    def reject(args):
        # Reject *all* possible successor and reply combinations, including
        # one that both accepts the message and returns the wrong status.
        prefix = call("tz_step", *args)[:-1]
        tests.append("∀(p : ℤ). ∀(g : ℤ). ∀(v : ℤ). ∀(c : Bool). ∀(ct : ℤ). "
                     "∀(d : Bool). ∀(dt : ℤ). ∀(owner : ℤ). ∀(rd : Bool). ∀(wr : Bool). "
                     "∀(x : ℤ). ∀(e : ℤ). ∀(b : ℤ). ∀(reply : ℤ). ¬" + prefix +
                     ",p,g,v,c,ct,d,dt,owner,rd,wr,x,e,b,reply)")

    states, _ = LIFE["reachable"](LIFE["START"])
    for state in states:
        p, cpu, dma = state
        s = Record(p, 17, 17 if p == 0 else 18, cpu, 3, dma, 3)
        owner = CONTROLLER if p in (2, 3, 4) else 0
        row = LIFE["edges"](state)
        if p == 5:
            row[11] = LIFE["START"]
        for op, (np, nc, nd) in row.items():
            ev = message(s, op)
            who = 100 + ev.role
            key = Credential(who, who, ev.obj, ev.gen, ev.epoch, ev.extent, ev.port)
            if op == 11:
                n = Record(original=19, public=19)
            else:
                n = replace(s, phase=np, public=18 if op == 3 else s.public,
                            cpu=nc, dma=nd, ct=3+(op == 1), dt=3+(op == 2))
            next_owner = CONTROLLER if np in (2, 3, 4) else 0

            def args(cred=key, event=ev, rd=p == 0, wr=p == 0, x=0):
                return (*CONFIG, *astuple(s), owner, rd, wr, x, *astuple(cred), *astuple(event))

            # Exercise the same public result for different payloads and
            # each permissible ordinary grant, including read-only.
            rights = list(product((False, True), repeat=2)) if p == 0 else [(False, False)]
            for rd, wr in rights:
                for x in ((0,) if p == 5 else (0, 203)):
                    request = args(rd=rd, wr=wr, x=x)
                    if op in (1, 2) and not wr:
                        reject(request)
                        continue
                    after = (*astuple(n), next_owner, rd and np == 0, wr and np == 0,
                             0 if op == 10 else x, *CONFIG[1:], 2 if op == 10 else 1)
                    tests.append(call("tz_step", *request, *after))
                    covered.add(op)

            # Keep the message valid while changing only the credential,
            # and vice versa. Otherwise two faults could mask one another.
            for field in ("actor", "holder", "obj", "generation", "epoch", "extent", "port"):
                reject(args(cred=replace(key, **{field: getattr(key, field)+1})))
            for field in ("obj", "gen", "epoch", "extent", "port", "ticket"):
                reject(args(event=replace(ev, **{field: getattr(ev, field)+1})))
            for role in range(9):
                if role != ev.role:
                    reject(args(event=replace(ev, role=role)))
            reject(args(cred=replace(key, actor=0, holder=0)))
            if op == 9:
                # A second authenticated controller with the correct
                # object, generation and authority still lacks the claim.
                reject(args(cred=replace(key, actor=202, holder=202)))
                reject(args(event=replace(ev, proof=False)))
            if op in (6, 7, 8):
                reject(args(cred=replace(key, port=3-ev.port)))
            if op == 4:
                for unknown in (0, 12, 13, 14, 15):
                    reject(args(event=replace(ev, op=unknown)))
    require(covered == set(range(1, 12)), covered)
    return tests


def main():
    check(MODEL, 8)
    tests = cases()
    faults = [
        ("TZ03", "actor = holder", "true"),
        ("TZ03", "co = o", "true"),
        ("TZ03", "cg = g", "true"),
        ("TZ03", "ce = e", "true"),
        ("TZ03", "cb = b", "true"),
        ("TZ03", "cp = port", "true"),
        ("TZ05", "actor = owner", "true"),
        ("TZ05", "op = 4 then actor", "op = 4 then 1"),
        ("TZ06", "(op ≠ 1 ∧ op ≠ 2) ∨ wr", "true"),
        ("TZ06", "rd ∧ op ≠ 3", "rd ∨ op = 4"),
        ("TZ06", "wr ∧ op ≠ 3", "wr ∨ op = 11"),
        ("TZ07", "ne = e", "ne = e+1"),
        ("TZ07", "nb = b", "nb = b+1"),
        ("TZ07", "then 0 else x", "then 0 else 0"),
        ("TZ08", "then 2 else 1", "then 2 else x"),
        ("TZ08", "tz_allow(actor,holder", "x = 0 ∧ tz_allow(actor,holder"),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        for file in ("teardown_lifecycle.kleis", "teardown_identity.kleis"):
            shutil.copy(MODEL.with_name(file), tmp)
        theory = Path(tmp) / MODEL.name
        source = MODEL.read_text()
        theory.write_text(source)
        path = Path(tmp) / "authority_probes.kleis"
        for i in range(0, len(tests), 200):
            group = tests[i:i+200]
            path.write_text(f'import "{MODEL.name}"\n' + "".join(
                f'example "authority {i+j}" {{ assert({expr}) }}\n' for j, expr in enumerate(group)))
            check(path, len(group))
        rules, laws = source.split('example "TZ01', 1)
        for law, old, new in faults:
            require(rules.count(old) == 1, old)
            theory.write_text(rules.replace(old, new) + 'example "TZ01' + laws)
            check(theory, 8, mutation=law)
            print(f"{law} detected mutation of {old}")
        # A confused issuer in the original dispatch must also be caught
        # by the independent role table in the refinement.
        theory.write_text(source)
        parent = Path(tmp) / "teardown_lifecycle.kleis"
        old = "op = 3 then role = 1"
        require(parent.read_text().count(old) == 1, old)
        parent.write_text(parent.read_text().replace(old, "op = 3 then role = 2"))
        check(theory, 8, mutation="TZ04")
    print(f"FM15.03: 8 obligations, 11 actions, {len(tests)} probes, {len(faults)+1} mutations detected")


if __name__ == "__main__":
    main()

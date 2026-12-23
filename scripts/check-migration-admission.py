"""FM11. Compare the unit-arc editor net to independent slot and mover rules."""
from itertools import product
from pathlib import Path
import runpy
import shutil
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/migration_admission.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]
PHASES = (("open", "free"), ("open", "unavailable"), ("open", "refused"),
          ("reserved", "drain"), ("reserved", "quarantine"))
SLOTS = ("credit", "pin", "reply")
STATES = list(product(range(5), range(3), range(3)))
MARKS = [{"start"}] + [
    {"owner", *PHASES[p], "cpu_" + SLOTS[c], "dma_" + SLOTS[d]}
    for p, c, d in STATES
] + [{"owner", "reserved", end} for end in ("ready", "aborted")] + [{"observed"}]
READY, ABORTED, END = range(len(MARKS) - 3, len(MARKS))
OBS = ("observe_refusal", "observe_ready", "observe_abort")


def index(p, c, d):
    return STATES.index((p, c, d)) + 1


def edges(i):
    if i == 0:
        return {"initialize": index(0, 0, 0)}
    if i >= READY:
        return {} if i == END else {OBS[1 if i == READY else 2]: END}
    p, c, d = STATES[i - 1]
    out = {}
    for port, slot in (("cpu", c), ("dma", d)):
        # A port always has its own return path, even after timeout.
        choices = ({"admit": 1} if p < 3 else {}, {"reply": 2, "cancel": 0}, {"fence": 0})
        for event, dest in choices[slot].items():
            out[event + "_" + port] = index(p, dest, d) if port == "cpu" else index(p, c, dest)
    if p == 0:
        out.update(compete=index(1, c, d), close=index(3, c, d))
    if p == 1:
        out["refuse"] = index(2, c, d)
    if p == 3:
        out["timeout"] = index(4, c, d)
    if c == d == 0 and p >= 2:
        action, target = ((OBS[0], END), ("capture", READY), ("abort", ABORTED))[p - 2]
        out[action] = target
    return out


def rank(i):
    if i >= READY:
        return 0
    p, c, d = STATES[i - 1]
    if p < 3:
        raise ValueError("gate reopened")
    return (5 - p) + (0, 2, 1)[c] + (0, 2, 1)[d]


def verify(path):
    check_editor_net(path, list(map(frozenset, MARKS)), edges, "start", OBS)


def check_missing_guards(folder):
    # Drop one directed input arc at a time, retaining valid Kleis syntax.
    lines = GRAPH.read_text().splitlines(keepends=True)
    mutant = folder / "missing_guard.kleis"
    for place, event in (("open", "admit_cpu"), ("dma_credit", "capture"),
                         ("cpu_credit", "abort")):
        bad = [line for line in lines if not (f'[["{place}"' in line and f'],["{event}"' in line)]
        if len(bad) != len(lines) - 1:
            raise ValueError(f"missing mutation target {place} -> {event}")
        mutant.write_text("".join(bad))
        try:
            verify(mutant)
        except ValueError as exc:
            if not str(exc).startswith(("unexpected choices", "wrong successor",
                                        "unsafe token duplication")):
                raise
        else:
            raise ValueError(f"missed missing guard {place} -> {event}")


def main():
    verify(GRAPH)
    check(MODEL, 4)
    cases = []
    for p, c, d in STATES:
        i = index(p, c, d)
        actions = edges(i)
        if not actions or (p >= 3 and any(rank(j) >= rank(i) for j in actions.values())):
            raise ValueError(f"stuck or non-decreasing at {MARKS[i]}")
        for expr, enabled in [(f"ma_open({p})", "open" in MARKS[i]),
                              (f"ma_capture({p},{c},{d})", "capture" in actions),
                              (f"ma_abort({p},{c},{d})", "abort" in actions)]:
            cases.append(f"{expr} = {str(enabled).lower()}")
    # Identify the only external event in a stalled DMA trace. The independent
    # return path prevents internal credit contention but cannot force a fence.
    if edges(index(4, 0, 2)) != {"fence_dma": index(4, 0, 0)}:
        raise ValueError("quarantine must retain a replied DMA slot")
    for s, cancel, ack, ticket, final in product(range(3), (0, 1), (1, 2), (8, 9), (0, 1)):
        valid = s == (1 if cancel else 2) and ack == 2 and ticket == 9 and final == 1
        cases.append(f"ma_release({s},{str(bool(cancel)).lower()},2,{ack},9,{ticket},"
                     f"{str(bool(final)).lower()}) = {str(valid).lower()}")
    with tempfile.TemporaryDirectory() as tmp:
        for name in ("fabric_placement", "fabric_migration", "fabric_migration_state", MODEL.stem):
            shutil.copy(MODEL.with_name(name + ".kleis"), tmp)
        probe = Path(tmp) / "cases.kleis"
        probe.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "FM11 {n}" {{ assert({expr}) }}\n' for n, expr in enumerate(cases)))
        check(probe, len(cases))
        check_missing_guards(Path(tmp))
    print(f"4 obligations, {len(cases)} guard checks, all 18 closed markings decrease")
    explore = runpy.run_path(str(ROOT / "scripts/check-migration-state.py"))["explore"]
    for split in (True, False):
        explore(split, set())


if __name__ == "__main__":
    main()

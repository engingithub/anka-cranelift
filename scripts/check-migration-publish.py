"""FM12. Compare graph arcs with an independent publication state machine."""
from collections import Counter
from itertools import product
from pathlib import Path
import json
import runpy
import shutil
import subprocess
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/migration_publish.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]
OBS = ("observe_abort", "observe_commit")


def contract():
    # State names below belong to the reference model, independent of
    # editor numbering. Only publish changes ownership. A late fence
    # always joins discard even if the copy happened to finish correctly.
    old = {"owner_A", "private_B", "scrubber"}
    marks = {"start": {"start"}, "copy": old | {"partial", "engine"},
             "wait": old | {"quarantine", "engine"}, "full": old | {"full"},
             "decision": old | {"recheck"}, "rollback": old | {"discard"},
             "abort": {"owner_A", "aborted"}, "commit": {"owner_B", "committed"}}
    edges = {
        "start": {"begin": "copy"},
        "copy": {"copy_timeout": "wait", "finish_fenced": "full"},
        "wait": {"late_fence": "rollback"},
        "full": {"bad_metadata": "rollback", "verify_image": "decision"},
        "decision": {"stale_grant": "rollback", "version_limit": "rollback",
                     "publish": (False, False, False)},
        "rollback": {"scrub_B": "abort"},
        "abort": {OBS[0]: "end"}, "commit": {OBS[1]: "end"}, "end": {},
    }
    for cpu, dma, fault in product((False, True), repeat=3):
        state = cpu, dma, fault
        marks[state] = {"owner_B", "old_A", "scrubber", "contained" if fault else "forward",
                        "cpu_clear" if cpu else "cpu_pending", "dma_clear" if dma else "dma_pending"}
        row = edges[state] = {}
        if not cpu:
            row["ack_cpu"] = (True, dma, fault)
        if not dma:
            row["ack_dma"] = (cpu, True, fault)
        if not fault:
            row["post_fault"] = (cpu, dma, True)
        if cpu and dma:
            row["recover_scrub" if fault else "scrub_A"] = "commit"
    marks["end"] = {"observed"}
    return marks, edges


def verify(path, marks, edges):
    keys = list(marks)
    rows = [{a: keys.index(t) for a, t in edges[k].items()} for k in keys]
    check_editor_net(path, [frozenset(marks[k]) for k in keys], rows.__getitem__, "start", OBS)


def paths(edges, withheld=()):
    # Explore whole histories so merged markings cannot hide rollback
    # after publication or two notifications on one path.
    outcomes = Counter()

    def walk(state, trace, seen):
        if state in seen:
            raise ValueError(f"cycle after {trace}")
        if state == "end":
            published = "publish" in trace
            scrub = [a for a in trace if a in ("scrub_A", "recover_scrub", "scrub_B")]
            expected = ("recover_scrub" if "post_fault" in trace else "scrub_A") if published else "scrub_B"
            if scrub != [expected] or trace[-1] != OBS[int(published)]:
                raise ValueError(trace)
            if published and not {"ack_cpu", "ack_dma"} <= set(trace[:trace.index(expected)]):
                raise ValueError(trace)
            outcomes[expected] += 1
            return
        actions = edges[state].keys() - set(withheld)
        if not actions:
            outcomes["wait"] += 1
        for event in actions:
            walk(edges[state][event], trace + [event], seen | {state})

    walk("start", [], set())
    return outcomes


def bit(x):
    return str(x).lower()


def probes():
    # Exhaust the Boolean decision inputs at one ordinary epoch. Probe
    # both sides of the unsigned limit separately to avoid wrapping.
    for flags in product((False, True), repeat=8):
        fence, expired, *checks = flags
        result = 10 if not fence else (4 if not expired and all(checks) else 6)
        yield f"mp_decide(7,{','.join(map(bit, flags))}) = {result}"
    for e in (0, 2**64-2, 2**64-1, 2**64):
        yield (f"∀(v : ℤ). v = {e} → mp_decide(v,true,false,true,true,true,true,true,true)"
               f" = {4 if e < 2**64-1 else 6}")
    for phase, cpu, dma, owner in product((4, 6, 10), (False, True), (False, True), (False, True)):
        yield (f"mp_scrub_a({phase},{bit(cpu)},{bit(dma)},{bit(owner)}) = "
               f"{bit(phase == 4 and cpu and dma and owner)}")
    # Two chunks split one tagged eight-byte cell. No valid tag can be
    # installed on the partial prefix, even if the first word matches.
    for prefix in (0, 4, 8):
        for i in range(8):
            yield f"ms_copy({i},{prefix},{i+1},0) = {i+1 if i < prefix else 0}"
        for tag, init in product((False, True), repeat=2):
            yield f"ms_cell(0,8,{prefix},{bit(tag)},{bit(init)}) = {bit(prefix == 8 and tag and init)}"


def exact_boundary():
    # Independent integer check of the epoch guard, bypassing Kleis
    # expression evaluation. All other publication preconditions hold.
    cases = [(0, 4), (2**64 - 2, 4), (2**64 - 1, 6), (2**64, 6)]
    smt = "(define-fun phase ((e Int)) Int (ite (and (>= e 0) (< e 18446744073709551615)) 4 6))\n"
    for e, expected in cases:
        smt += f"(push) (assert (distinct (phase {e}) {expected})) (check-sat) (pop)\n"
    out = subprocess.run(["z3", "-in"], input=smt, text=True, capture_output=True, check=True)
    if out.stdout.split() != ["unsat"] * len(cases):
        raise ValueError(out.stdout)


def main():
    marks, edges = contract()
    verify(GRAPH, marks, edges)
    complete = paths(edges)
    if complete != Counter(scrub_B=4, scrub_A=2, recover_scrub=6):
        raise ValueError(complete)
    print("Complete histories:", complete)
    for event in ("late_fence", "ack_cpu", "ack_dma", "recover_scrub"):
        result = paths(edges, [event])
        if not result["wait"] or (event.startswith("ack") and result != Counter(scrub_B=4, wait=2)):
            raise ValueError((event, result))
        print(f"Without {event}:", result)
    exact_boundary()
    check(MODEL, 7)
    with tempfile.TemporaryDirectory() as tmp:
        for name in ("fabric_placement", "fabric_migration", "fabric_migration_state", MODEL.stem):
            shutil.copy(MODEL.with_name(name + ".kleis"), tmp)
        cases = Path(tmp) / "cases.kleis"
        tests = list(probes())
        cases.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "publication {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(tests)))
        check(cases, len(tests))
        print(f"7 obligations, {len(tests)} concrete checks")
        header, data = GRAPH.read_text().split("define graph_nets = ")
        arcs = json.loads(data)
        for src, dst in (("engine", "late_fence"), ("recheck", "publish"),
                         ("dma_clear", "scrub_A"), ("cpu_clear", "recover_scrub"),
                         ("scrubber", "scrub_B")):
            bad = [a for a in arcs if [port[0] for port in a[1]] != [src, dst]]
            if len(bad) != len(arcs) - 1:
                raise ValueError((src, dst))
            mutant = Path(tmp) / "mutant.kleis"
            mutant.write_text(header + "define graph_nets = [\n" +
                              ",\n".join(map(json.dumps, bad)) + "\n]\n")
            try:
                verify(mutant, marks, edges)
            except ValueError as exc:
                if not str(exc).startswith(("unexpected choices", "wrong successor", "unsafe token")):
                    raise
            else:
                raise ValueError(f"missed missing guard {src} -> {dst}")
        print("5 missing arcs detected")


if __name__ == "__main__":
    main()

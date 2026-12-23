"""FM15. Bounded one-safe migration net, Kleis correspondence and progress."""
from collections import Counter, deque
from dataclasses import astuple, replace
from functools import lru_cache
import argparse
import json
from pathlib import Path
import runpy
import shutil
import tempfile

from check_entry_net import fire_unit

ROOT = Path(__file__).resolve().parents[1]
BASE = runpy.run_path(str(ROOT / "scripts/check-migration-invariants.py"))
State, call, check = (BASE[k] for k in ("State", "call", "check"))
LIMIT = 512
PHASES = ("open", "drain", "engine", "decision", "published", "clean_old",
          "clean_private", "commit", "abort", "drain_wait", "engine_wait",
          "captured", "forward")
GROUPS = (PHASES, ("cpu_free", "cpu_pin", "cpu_reply"),
          ("dma_free", "dma_pin", "dma_reply"), ("empty", "half", "full"),
          ("cpu_pending", "cpu_ack"), ("dma_pending", "dma_ack"), ("revoked", "grant"))
START = frozenset(("open", "cpu_free", "dma_free", "empty", "cpu_pending", "dma_pending", "grant"))
# A pending bit means no receipt recorded, including before publication.
# Model a cumulative four-byte report and a full eight-byte report.
ACTIONS = dict(enumerate("""
issue_cpu issue_dma reply_cpu reply_dma fence_cpu fence_dma cancel_cpu cancel_dma
isolate_dma close capture drain_timeout drained_abort copy no_engine progress
finish failed_fence copy_timeout late_fence publish reject ack_cpu ack_dma
fault authorize scrub notify revoke
""".split(), 1))
EVENTS = {name: (op, -1, True) for op, name in ACTIONS.items()}
del EVENTS["progress"]
EVENTS.update(half_copy=(16, 4, True), full_copy=(16, 8, True), bad_image=(22, -1, False))


def require(value, message):
    if not value:
        raise ValueError(message)


def net():
    """Expand read arcs and mutually exclusive variants into unit arcs."""
    arcs = []

    def arc(name, before, after, read=""):
        src, dst, keep = (frozenset(x.split()) for x in (before, after, read))
        require(name in EVENTS and (src | dst | keep) <= set().union(*GROUPS), name)
        arcs.append((name, src | keep, dst | keep))

    for port in ("cpu", "dma"):
        free, pin, replied = (port + suffix for suffix in ("_free", "_pin", "_reply"))
        arc("issue_" + port, free, pin, "open grant")
        arc("reply_" + port, pin, replied)
        arc("fence_" + port, replied, free)
        arc("cancel_" + port, pin, free)
        for phase in ("published", "forward"):
            arc("ack_" + port, port + "_pending", port + "_ack", phase)
    for held in ("dma_pin", "dma_reply"):
        arc("isolate_dma", held, "dma_free", "drain_wait")
    arc("close", "open", "drain", "grant")
    arc("capture", "drain", "captured", "cpu_free dma_free")
    arc("drain_timeout", "drain", "drain_wait")
    arc("drained_abort", "drain_wait", "clean_private", "cpu_free dma_free")
    arc("copy", "captured", "engine")
    arc("no_engine", "captured", "clean_private")
    for phase in ("engine", "engine_wait"):
        arc("half_copy", "empty", "half", phase)
        for prefix in ("empty", "half"):
            arc("full_copy", prefix, "full", phase)
    arc("finish", "engine", "decision", "full")
    arc("failed_fence", "engine", "clean_private")
    arc("copy_timeout", "engine", "engine_wait")
    arc("late_fence", "engine_wait", "clean_private")
    arc("publish", "decision", "published", "grant full")
    arc("reject", "decision", "clean_private", "revoked")
    arc("bad_image", "decision", "clean_private")
    arc("fault", "published", "forward")
    for phase in ("published", "forward"):
        arc("authorize", phase, "clean_old", "cpu_ack dma_ack")
    arc("scrub", "clean_old", "commit")
    arc("scrub", "clean_private", "abort")
    arc("notify", "commit full cpu_ack dma_ack", "open empty cpu_pending dma_pending")
    for prefix in ("empty", "half", "full"):
        arc("notify", "abort " + prefix, "open empty")
    arc("revoke", "grant", "revoked")
    return arcs


def choices(mark, arcs):
    row = {}
    for name, pre, post in arcs:
        if pre <= mark:
            require(name not in row, f"ambiguous variants for {name}")
            row[name] = fire_unit(mark, pre, post, name)
    return row


def explore(start, edges, terminals, limit):
    """BFS without observer edges. Preserve shortest paths, including to dead ends."""
    todo, paths, rows = deque([start]), {start: []}, {}
    while todo:
        mark = todo.popleft()
        row = rows[mark] = edges(mark)
        require(mark not in terminals or not row, f"enabled terminal at {paths[mark]}")
        for name, target in row.items():
            if target not in paths:
                require(len(paths) < limit, f"truncated at {limit} via {paths[mark] + [name]}")
                paths[target] = paths[mark] + [name]
                todo.append(target)
    require(terminals <= rows.keys(), "unreachable terminal")
    return rows, paths


def project(mark):
    require(len(mark) == len(GROUPS) and all(len(mark.intersection(g)) == 1 for g in GROUPS),
            f"broken resource invariant {mark}")
    p, c, d, k, h, j, live = [next(i for i, x in enumerate(g) if x in mark) for g in GROUPS]
    # Canonical representatives after renaming fresh IDs and physical sides.
    # Offset 7 sees a tagged byte only at full prefix. Scrub clears the
    # obsolete side. Port finals are no-effect to isolate control progress.
    old, new = p != 7, k == 2 and p != 8
    return State(phase=p, attempt=1, live=bool(live), cpu=c, ct=1, dma=d, dt=1,
                 prefix=4*k, cpu_ack=bool(h), dma_ack=bool(j),
                 src=42 if old else 0, src_init=old, src_tag=old,
                 dst=42 if new else 0, dst_init=new, dst_tag=new)


def compare(rows):
    """Check every label, including disabled ones, against the real Kleis guards.
    For positive cases require the complete successor before canonicalization.
    fi_step defines each field by equality, hence there is no second target.
    """
    tests = []
    for index, (mark, row) in enumerate(rows.items()):
        s = project(mark)
        before = astuple(s)
        for name, (op, z, ok) in EVENTS.items():
            ticket = 2 if op in (1, 2, 10) else 1
            event = (op, 1, 2, 7, ticket, z, ok)
            if name in row:
                target = project(row[name])
                after = replace(target, ct=1 + (op == 1), dt=1 + (op == 2),
                                attempt=1 + (op == 10), epoch=7 + (op == 21),
                                reverse=op == 28 and s.phase == 7)
                expr = call("fi_step", 1, 2, 7, *before, *event, *astuple(after))
            else:
                expr = "¬" + call("fi_enabled", 1, 2, s.phase, *before[2:12], *event)
            tests.append(f'example "S{index} {name}" {{ assert({expr}) }}\n')
    kleis_tests(tests)
    return len(tests)


def kleis_tests(tests, negative=False):
    with tempfile.TemporaryDirectory() as tmp:
        for stem in ("fabric_placement", "fabric_migration", "fabric_migration_state",
                     "migration_publish", "fabric_migration_invariants"):
            shutil.copy(ROOT / "theories" / (stem + ".kleis"), tmp)
        path = Path(tmp) / "protocol.kleis"
        for i in range(0, len(tests), 500):
            batch = tests[i:i+500]
            path.write_text('import "fabric_migration_invariants.kleis"\n' + "".join(batch))
            check(path, len(batch), negative=negative)


# Weak fairness applies to a class of alternatives, never to every
# competing result. For example DMA may retire normally or by isolation.
# Engine progress and success are optional because a deadline provides
# an escape. A late fence after timeout is still mandatory.
INTERNAL = {
    "controller": {"capture", "drained_abort", "copy", "no_engine", "publish",
                   "reject", "bad_image", "authorize", "notify"},
    "deadline": {"drain_timeout", "copy_timeout"},
}
EXTERNAL = {
    "cpu_final": {"reply_cpu", "cancel_cpu", "fence_cpu"},
    "dma_final_or_isolation": {"reply_dma", "cancel_dma", "fence_dma", "isolate_dma"},
    "engine_fence": {"late_fence"},
    "cpu_invalidation": {"ack_cpu"},
    "dma_invalidation": {"ack_dma"},
    "scrub_confirmation": {"scrub"},
}
OPTIONAL = {"issue_cpu", "issue_dma", "close", "revoke", "fault", "half_copy",
            "full_copy", "finish", "failed_fence"}
FAIR = {**INTERNAL, **EXTERNAL}


def progress(rows, paths, baseline=True):
    """Analyze the suffix starting at close and ending at notification.

    Every active SCC must be a singleton. Check that stronger property
    before reducing infinite executions to a last marking plus delay.
    An absent response can then be represented by repeating delay forever.
    """
    require(set.union(OPTIONAL, *FAIR.values()) == EVENTS.keys(), "unclassified action")
    require(len(OPTIONAL) + sum(map(len, FAIR.values())) == len(EVENTS), "ambiguous class")
    active = {s for s in rows if "open" not in s}
    visiting = set()

    @lru_cache(None)
    def height(s):
        if s not in active:
            return 0
        require(s not in visiting, f"active cycle via {paths[s]}")
        visiting.add(s)
        require(rows[s], f"internal dead end via {paths[s]}")
        value = 1 + max(height(t) for t in rows[s].values())
        visiting.remove(s)
        return value

    maximum = max(map(height, active))
    waits, lassos = Counter(), {}
    for s, row in rows.items():
        if s not in active:
            if baseline:
                require(row or {"revoked", "cpu_free", "dma_free"} <= s, f"stuck port {paths[s]}")
            continue
        groups = [group for group, actions in FAIR.items() if actions.intersection(row)]
        require(groups, f"fair delay forever at {paths[s]}")
        if not INTERNAL.keys() & set(groups):
            waits[",".join(groups)] += 1
        # The BFS order gives the shortest prefix to an infinite delay
        # fair under all remaining assumptions. Optional actions can stop.
        if len(groups) == 1:
            lassos.setdefault(groups[0], {"prefix": paths[s], "cycle": ["delay"],
                                           "enabled": sorted(row)})
    if baseline:
        require(lassos.keys() == FAIR.keys(), "missing fairness counterexample")
    return dict(active=len(active), max_events_after_close=maximum,
                external_waits=dict(waits), without_fairness=lassos)


def failures(arcs):
    """Disable each external responder permanently, including before close.
    A silent DMA device alone is survivable if isolation is independent.
    If isolation uses the frozen stack, even a willing responder is blocked.
    """
    results = {}
    dma = EXTERNAL["dma_final_or_isolation"] - {"isolate_dma"}
    for cause, missing in [*EXTERNAL.items(), ("dma_silent", dma), ("frozen_stack", dma)]:
        def edges(mark):
            row = choices(mark, arcs)
            return {a: t for a, t in row.items() if a not in missing and
                    not (cause == "frozen_stack" and a == "isolate_dma" and "open" not in mark)}

        rows, paths = explore(START, edges, set(), LIMIT)
        # Optional fault injection and revocation do not count as service.
        blocked = [s for s in rows if "open" not in s and not (set(rows[s]) - OPTIONAL)]
        require(bool(blocked) == (cause != "dma_silent"), f"unexpected wait for {cause}")
        if blocked:
            s = blocked[0]
            results[cause] = {"prefix": paths[s], "marking": sorted(s),
                              "missing": sorted(choices(s, arcs).keys() - rows[s].keys())}
            if cause == "frozen_stack":
                require("drain_wait" in s and "isolate_dma" in results[cause]["missing"], cause)
                results[cause]["wait_cycle"] = ["drain", "DMA retirement", "isolation",
                                                "frozen stack", "drain"]
        else:
            progress(rows, paths, baseline=False)
            results[cause] = {"blocked": 0}
        stranded = [s for s in rows if "open" in s and not rows[s] and
                    not {"cpu_free", "dma_free"} <= s]
        if stranded:
            # A revoked open object is not quiescent while any pin remains.
            # FM14 scopes isolation to drain_wait, so preserve this separate
            # availability gap instead of counting it as a completed move.
            results[cause]["outside_attempt"] = paths[stranded[0]]
        if cause == "dma_silent":
            require(stranded and paths[stranded[0]] == ["issue_dma", "revoke"],
                    "revisit pre-close isolation gap")
    return results


def adversarial(rows, paths):
    """Perturb one actual successor at its shortest enabling prefix.
    Each mutant must be explicitly disproved by Kleis, not merely fail to run.
    """
    mutations = {
        "early_pin_release": ("reply_dma", dict(dma=0)),
        "skipped_metadata": ("full_copy", dict(dst_tag=False)),
        "missing_invalidation": ("authorize", dict(dma_ack=False)),
        "epoch_reuse": ("publish", dict(epoch=7)),
        "premature_scrub": ("publish", dict(src=0, src_init=False, src_tag=False)),
    }
    traces, tests = {}, []
    for fault, (name, change) in mutations.items():
        if fault == "missing_invalidation":
            s = next(s for s in rows if {"published", "cpu_ack", "dma_pending"} <= s)
            after = replace(project(s), phase=5)
        else:
            s = next(s for s in rows if name in rows[s])
            after = project(rows[s][name])
        before = project(s)
        op, z, ok = EVENTS[name]
        if name == "publish":
            after = replace(after, epoch=8)
        after = replace(after, **change)
        expr = call("fi_step", 1, 2, 7, *astuple(before), op, 1, 2, 7, 1, z, ok, *astuple(after))
        tests.append(f'example "{fault}" {{ assert({expr}) }}\n')
        traces[fault] = paths[s] + [name]
    kleis_tests(tests, negative=True)
    return traces


def self_test():
    # Multiple simultaneous initial tokens, read arcs, two distinct terminal
    # markings and a recurring branch. No observer is needed to stop BFS.
    start = frozenset(("ready", "credit"))
    arcs = [(a, start, frozenset((a, "credit"))) for a in ("ok", "abort", "busy")]
    arcs.append(("retry", frozenset(("busy", "credit")), start))
    ends = {post for name, _, post in arcs if name in ("ok", "abort")}
    def edges(s):
        return choices(s, arcs)

    rows, _ = explore(start, edges, ends, 4)
    require(len(rows) == 4 and sum(map(len, rows.values())) == 4, "recurring net")
    for label, operation in (
        ("truncated", lambda: explore(start, edges, ends, 3)),
        ("enabled terminal", lambda: explore(start, edges, {start}, 4)),
        ("unreachable terminal", lambda: explore(start, edges, {frozenset()}, 4)),
        ("unsafe token", lambda: fire_unit(start, {"ready"}, {"credit"}, "duplicate")),
        ("disabled", lambda: fire_unit(start, {"absent"}, set(), "missing")),
        ("ambiguous", lambda: choices(start, arcs + arcs)),
    ):
        try:
            operation()
        except ValueError as exc:
            require(label in str(exc), str(exc))
        else:
            raise ValueError(f"missed {label}")


def run():
    self_test()
    arcs = net()
    rows, paths = explore(START, lambda s: choices(s, arcs), set(), LIMIT)
    require(set().union(*rows.values()) == EVENTS.keys(), "missing action")
    require(len({project(s) for s in rows}) == len(rows), "aliased markings")
    require(len(EVENTS) == 31 and {e[0] for e in EVENTS.values()} == set(range(1, 30)),
            "incomplete event alphabet")
    summary = dict(initial=sorted(START), limit=LIMIT, states=len(rows),
                   edges=sum(map(len, rows.values())), kleis_checks=compare(rows),
                   progress=progress(rows, paths), failures=failures(arcs),
                   rejected=adversarial(rows, paths))
    # Negative tests on the actual reachable graph. Never certify a
    # missing service edge or an effective in-attempt cycle as progress.
    waiting = next(s for s in rows if "captured" in s)
    for broken, reason in (({}, "internal dead end"), ({"copy": waiting}, "active cycle"),
                           ({"revoke": next(t for t in rows if "open" in t)}, "fair delay")):
        try:
            progress({**rows, waiting: broken}, paths, baseline=False)
        except ValueError as exc:
            require(reason in str(exc), str(exc))
        else:
            raise ValueError(f"undetected {reason}")
    # This separate two-request model retains the shared queue and pool
    # omitted by the one-object abstraction. Check both victims under
    # rotating turns and retain weakly fair cycles without rotation.
    repeat = runpy.run_path(str(ROOT / "scripts/check-migration-contention.py"))["repeat"]
    summary["arbitration"] = {
        f"pool_{pool}_rotate_{rotate}": repeat(pool, rotate)
        for pool in (1, 2) for rotate in (False, True)}
    return summary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh the checked evidence file")
    args = parser.parse_args()
    report = run()
    text = json.dumps(report, indent=2, sort_keys=True) + "\n"
    evidence = ROOT / "mcpur2/migration-protocol.json"
    if args.write:
        evidence.write_text(text)
    else:
        require(evidence.read_text() == text, "evidence changed, inspect before refreshing")
    print(f"FM15: {report['states']} states, {report['edges']} edges, "
          f"{report['kleis_checks']} Kleis comparisons, {report['progress']['active']} active")

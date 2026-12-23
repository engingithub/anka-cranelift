"""FM15.06. Explore reserved recovery service and retain replayable failures."""
from functools import cache
from itertools import product
import json
from pathlib import Path
import runpy
import sys
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_service.kleis"
RC = runpy.run_path(str(ROOT / "scripts/check-teardown-reclamation.py"))
check, require = RC["check"], RC["require"]
ACK = {6, 7, 8, 10, 12, 13}
NAMES = {4: "claim", 5: "timeout", 6: "cpu_final", 7: "dma_final",
         8: "isolate", 9: "authorize", 10: "confirm", 12: "cpu_inv", 13: "dma_inv"}


def pending(cpu=True, dma=True):
    return (1, cpu, dma, False, False)


@cache
def local(s):
    # Released objects have no more work. Churn starts a fresh, already
    # closed lifetime only after confirmation, never on timeout.
    return {} if s[0] == 5 else RC["edges"](s)


@cache
def height(s):
    return max((1 + height(n) for n in local(s).values()), default=0)


def room(stacks, parked, credits, held):
    return stacks > parked and credits > held


def pick(a, b, turn):
    for i in (turn, 1-turn):
        if (a, b)[i]:
            return i
    return None


def explore(fault="", missing=(frozenset(), frozenset()), repeat=False,
            start=None, turn=0):
    jobs = start or (pending(), pending())
    initial = (*jobs, turn, None)
    paths, todo, graph, stops = {initial: []}, [initial], {}, {}
    for state in todo:
        x, y, pref, busy = state
        pair = (x, y)
        row = graph[state] = {}
        if busy is not None:
            # A selected action runs to completion. It never waits for
            # new evidence or admits a second dispatch while running.
            i, op = busy
            dest = local(pair[i])[op]
            require(height(dest) < height(pair[i]), state)
            if repeat and op == 10:
                dest = jobs[i]
            new = list(pair)
            new[i] = dest
            row["finish"] = (*new, pref, None)
        else:
            ready = [local(s).keys() - missing[i] for i, s in enumerate(pair)]
            # Controls deliberately destroy independence. Parking the
            # sole stack across a wait prevents the handler running.
            parked = sum(s[0] == 2 and any(s[1:3]) for s in pair) if fault == "park" else 0
            held = sum(s[0] != 5 for s in pair) if fault == "queue" else 0
            for i, s in enumerate(pair):
                if not room(1, parked, 1, 0) or (fault == "frozen" and x[0] != 5):
                    ready[i].clear()
                if not room(1, parked, 2, held):
                    ready[i] -= ACK
                if fault == "owner" and i == 0:
                    ready[i].discard(9)
            winner = pick(*ready, pref)
            for i in range(2):
                if fault != "unrestricted" and i != winner:
                    continue
                for op in sorted(ready[i]):
                    row["AB"[i] + "." + NAMES[op]] = (x, y, 1-i, (i, op))
        if not row:
            stops[state] = paths[state]
        for label, target in row.items():
            if target not in paths:
                paths[target] = paths[state] + [label]
                todo.append(target)
    return graph, paths, stops


def starvation(graph, paths, victim):
    # Delete victim grants. A cycle must contain a fresh admission by
    # the other job, since all other completions strictly decrease height.
    # BFS from every such boundary gives a shortest loop for each anchor.
    anchors = {row["finish"] for s, row in graph.items()
               if s[3] == (1-victim, 10)}
    witnesses = []
    for root in anchors:
        todo, route = [root], {root: []}
        for s in todo:
            for label, t in graph[s].items():
                if label.startswith("AB"[victim] + "."):
                    continue
                trail = route[s] + [label]
                if t == root:
                    witnesses.append((paths[root], trail))
                    break
                if t not in route:
                    todo.append(t)
                    route[t] = trail
            else:
                continue
            break
    return min(witnesses, key=lambda w: (len(w[0]), len(w[1]), w), default=None)


def proofs():
    check(MODEL, 6)
    faults = [("TS01", "else 0", "else 1"), ("TS02", "else if b", "else if true"),
              ("TS03", "3 - w", "2"), ("TS04", "3 - w", "1"),
              ("TS05", "stacks > parked", "stacks > parked + 1"),
              ("TS06", "credits > held", "credits ≥ held")]
    tests = []
    for a, b, t in product((False, True), (False, True), range(2)):
        w = pick(a, b, t)
        tests.append(f"{RC['call']('ts_pick',a,b,t+1)} = {0 if w is None else w+1}")
    for s, p, c, h in product(range(3), repeat=4):
        term = RC['call']('ts_room', s, p, c, h)
        tests.append(term if room(s, p, c, h) else "¬" + term)
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "service.kleis"
        path.write_text(f'import "{MODEL}"\n' + "".join(
            f'example "probe {i}" {{ assert({term}) }}\n' for i, term in enumerate(tests)))
        check(path, len(tests))
        rules, laws = MODEL.read_text().split('example "TS01', 1)
        for law, old, new in faults:
            require(rules.count(old) == 1, old)
            path.write_text(rules.replace(old, new) + 'example "TS01' + laws)
            check(path, 6, mutation=law)


def editor(witness):
    prefix, loop = witness
    places = "ready claimed dma_left quiet cpu_clear clear scrub observed".split()
    marks = [frozenset([p]) for p in places]
    require(not prefix and loop[1::2] == ["finish"] * 7, witness)
    rows = [{label[2:]: (i+1) % 7} for i, label in enumerate(loop[::2])]
    rows[0]["serve_A"] = 7
    check_editor_net(MODEL.parent / "graph-editor" / MODEL.name, marks,
                     (rows + [{}]).__getitem__, "ready", {"serve_A"})


def wait_cycle(fault, state):
    # Edges point from a waiter to its dependency. Check that the
    # alleged resource holder and its pending action really coexist.
    x, y, _, busy = state
    require(busy is None, state)
    if fault == "owner":
        require(set(local(x)) == {9} and y[0] == 5, state)
        return []  # failed principal, no circular dependency
    if fault == "frozen":
        require(x[0] == 1, state)
        return ["release A", "worker", "stack in frozen A", "release A"]
    if fault == "park":
        for name, job in zip("AB", (x, y)):
            if job[0] == 2 and local(job).keys() & {6, 7}:
                drain = "drain " + name
                return [drain, "final handler", f"parked {name} stack", drain]
        raise ValueError(state)
    require(all(local(s) and local(s).keys() <= ACK for s in (x, y)), state)
    return ["release A or B", "evidence return", "both credits held", "release A or B"]


def evidence():
    results = {}
    starts = [pending(c, d) for c, d in product((False, True), repeat=2)]
    total = 0
    for a, b, t in product(starts, starts, range(2)):
        graph, _, stops = explore(start=(a, b), turn=t)
        require(stops and all(x[0] == y[0] == 5 for x, y, _, _ in stops), stops)
        total += len(graph)
    results["responsive"] = dict(profiles=32, states=total, max_dispatches=2*height(pending()))
    for fault in ("park", "queue", "frozen", "owner"):
        _, _, stops = explore(fault)
        # Both finals may arrive before claim, avoiding a parked wait.
        if fault == "park":
            stops = {s: path for s, path in stops.items() if s[0][0] != 5 or s[1][0] != 5}
        require(stops and all(x[0] != 5 or y[0] != 5 for x,y,_,_ in stops), fault)
        state = min(stops, key=lambda s: len(stops[s]))
        for terminal in stops:
            wait_cycle(fault, terminal)
        results[fault] = dict(prefix=stops[state], jobs=state[:2],
                              wait_cycle=wait_cycle(fault, state))
    # Suppress each responder independently and both DMA alternatives
    # together. Check every terminal, including the unaffected peer.
    for absent in [(6,), (7,), (8,), (7,8), (12,), (13,), (10,)]:
        _, _, stops = explore(missing=(frozenset(absent), frozenset()))
        blocked = absent not in ((7,), (8,))
        require(stops and all(y[0] == 5 and (x[0] != 5) == blocked and
                              set(local(x)) <= set(absent) for x,y,_,_ in stops), absent)
        state = min(stops, key=lambda s: len(stops[s]))
        results["silent_" + "_".join(map(str, absent))] = dict(prefix=stops[state], jobs=state[:2])
    for fault in ("unrestricted", ""):
        graph, paths, stops = explore(fault, repeat=True)
        require(not stops, fault)
        loops = [starvation(graph, paths, i) for i in range(2)]
        require(all(bool(loop) == bool(fault) for loop in loops), loops)
        results[fault or "rotate"] = dict(states=len(graph), prefix_and_loop=loops)
    editor(results["unrestricted"]["prefix_and_loop"][0])
    return results


if __name__ == "__main__":
    proofs()
    report = json.dumps(evidence(), indent=2) + "\n"
    path = ROOT / "mcpur2/teardown-service.json"
    if sys.argv[1:] == ["--record"]:
        path.write_text(report)
    else:
        require(path.read_text() == report, "service evidence drift")
    print("FM15.06: 6 laws, 89 probes, 6 mutations, 32 responsive profiles, "
          "4 resource/owner controls, 7 silence cases and 2 churn policies passed")

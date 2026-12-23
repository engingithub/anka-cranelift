"""Cross-check the SH01 Kleis net against an independent guarded arc table."""
from collections import deque
from itertools import product
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
THEORY = ROOT / "theories/kernel_entry.kleis"
NEGATIVE = THEORY.with_name("kernel_entry_false_witnesses.kleis")
START = (0, False, False)
LABELS = ("request", "fetch", "service", "allow", "deny", "emergency",
          "resumed", "denied", "reset-requested", "critical-stop")

# Arc input guards in order: frame slot, ready, allowed, bound, rescue.
# A dash means don't care. Emergency keeps the current saved-frame token.
ARCS = {
    0: [("1----", 1), ("0----", 5)],
    1: [("-1---", 2), ("-0---", 5)],
    2: [("-11--", 3), ("-10--", 4), ("-0---", 5)],
    3: [("-1-1-", 6), ("-1-0-", 5), ("-0---", 5)],
    4: [("-1-1-", 7), ("-1-0-", 5), ("-0---", 5)],
    5: [("----1", 8), ("----0", 9)],
}


def check(path, count, *, negative=False, mutation=None):
    titles = re.findall(r'^example "([^"]+)"', path.read_text(), re.M)
    if len(titles) != count or len(set(titles)) != count:
        raise SystemExit(f"Unexpected example list in {path}")
    result = subprocess.run(["kleis", "test", path.name], cwd=path.parent, timeout=120,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                            env=dict(os.environ, KLEIS_ROOT=str(ROOT.parent / "kleis")))
    passed = re.findall(r"^✅ (.+)$", result.stdout, re.M)
    disproved = re.findall(r"^❌ (.+)\n\s*Assertion disproved by Z3\.", result.stdout, re.M)
    if mutation:
        ok = (result.returncode == 1 and any(t.startswith(mutation + " ") for t in disproved)
              and sorted(passed + disproved) == sorted(titles))
    elif negative:
        ok = result.returncode == 1 and not passed and disproved == titles
    else:
        ok = result.returncode == 0 and not disproved and passed == titles + [f"{count} examples passed"]
    if not ok:
        raise SystemExit(f"Unexpected Kleis outcome for {path}\n{result.stdout[-2400:]}")


def cases(marking):
    p, frame, kernel = marking
    for bits in product("01", repeat=5):
        matches = [dst for pattern, dst in ARCS.get(p, ())
                   if all(a in ("-", b) for a, b in zip(pattern, bits))]
        if len(matches) != int(p < 6):
            raise SystemExit(f"Stuck or ambiguous transition at {marking} {bits}")
        dest = matches[0] if matches else 10
        held = dest in (1, 2, 3, 4) or (dest in (5, 8, 9) and frame)
        yield bits, (dest, held, dest in (1, 2, 3, 4))


def obligation(marking, bits, after):
    p, f, k = marking
    dest, held, kernel = after
    r, a, s, b, e = ("true" if bit == "1" else "false" for bit in bits)
    title = f"edge {p} {int(f)} {int(k)} {''.join(bits)}"
    tests = [f"ke_next({p},{r},{a},{s},{b},{e}) = {dest}"]
    if dest != 10:
        tests += [f"ke_frame({p},{str(f).lower()},{r},{a},{b}) = {str(held).lower()}",
                  f"ke_domain({p},{str(k).lower()},{r},{a}) = {str(kernel).lower()}"]
    return 'example "' + title + '" { assert(' + " ∧ ".join(tests) + ') }\n'


def explore(tmp):
    graph = {}
    queue = deque([START])
    checks = []
    while queue:
        m = queue.popleft()
        if m in graph:
            continue
        graph[m] = set()
        for bits, after in cases(m):
            checks.append(obligation(m, bits, after))
            if after[0] != 10:
                graph[m].add(after)
                queue.append(after)
    path = tmp / "edges.kleis"
    path.write_text('import "kernel_entry.kleis"\n' + "".join(checks))
    check(path, len(checks))
    if {m[0] for m in graph} != set(range(10)):
        raise SystemExit("Unreachable control place")

    def paths(m, prefix):
        if m in prefix:
            raise SystemExit(f"Cycle through {prefix} to {m}")
        prefix = prefix + [m]
        if not graph[m]:
            if m[0] < 6 or len(prefix) > 6:
                raise SystemExit(f"Stuck or too long: {prefix}")
            print(" -> ".join(LABELS[x[0]] for x in prefix))
        for nxt in sorted(graph[m]):
            paths(nxt, prefix)

    check_graph(graph)
    paths(START, [])
    print(f"{len(graph)} markings, {sum(map(len, graph.values()))} edges, "
          f"{len(checks)} input combinations matched Kleis")


def check_graph(expected):
    """Explore the actual Graph Editor arcs with ordinary unit-weight firing."""
    path = THEORY.parent / "graph-editor/kernel_entry.kleis"
    subprocess.run(["kleis", "check", str(path)], check=True, timeout=30)
    source = path.read_text()
    if 'define graph_domain = "petri_net"' not in source:
        raise SystemExit("Wrong editor domain")

    def table(key):
        return json.loads(re.search(rf"define graph_{key} = (\[.*?^\])", source, re.M | re.S)[1])

    rows = table("components")
    nodes = {row[0]: row for row in rows}
    places = {name for name, row in nodes.items() if row[2].endswith("Place")}
    transitions = nodes.keys() - places
    control = [row[0] for row in rows[:10]]
    if (len(nodes) != len(rows) or len(transitions) != 19
            or places != set(control) | {"frame", "bank", "empty", "observed"}
            or [n for n in places if nodes[n][2] == "SourcePlace"] != ["request"]
            or [n for n in places if nodes[n][2] == "SinkPlace"] != ["observed"]):
        raise SystemExit("Unexpected graph components")
    inputs = {t: set() for t in transitions}
    outputs = {t: set() for t in transitions}
    for _, ((a, _), (b, _)), _ in table("nets"):
        if (a in places) == (b in places):
            raise SystemExit(f"Non-bipartite connection {a} -> {b}")
        arcs, place = (inputs[b], a) if a in places else (outputs[a], b)
        if place in arcs:
            raise SystemExit(f"Duplicate arc {a} -> {b}")
        arcs.add(place)

    def tokens(m):
        p, f, k = m
        result = {control[p]}
        if f:
            result.add("frame")
        elif p in (5, 8, 9):
            result.add("empty")
        if k:
            result.add("bank")
        return frozenset(result)

    # Compare before bookkeeping. The editor needs one final sink even
    # though the CPU model distinguishes six terminal markings.
    sink = frozenset({"observed"})
    wanted = {tokens(m): {tokens(n) for n in successors} or {sink}
              for m, successors in expected.items()}
    wanted[sink] = set()
    initial = frozenset(p for p in places if nodes[p][6][0] == 1)
    if initial != tokens(START) or any(nodes[p][6][0] not in (0, 1) for p in places):
        raise SystemExit("Incorrect initial tokens")
    fired = set()
    seen = set()
    queue = deque([initial])
    while queue:
        m = queue.popleft()
        if m in seen:
            continue
        seen.add(m)
        successors = set()
        for t in transitions:
            if inputs[t] <= m:
                fired.add(t)
                remaining = m - inputs[t]
                if remaining & outputs[t]:
                    raise SystemExit(f"Firing {t} breaks one-safety at {m}")
                target = remaining | outputs[t]
                if (target == sink) != t.startswith("observe_"):
                    raise SystemExit(f"CPU/observer boundary crossed by {t}")
                successors.add(target)
                queue.append(target)
        if successors != wanted.get(m):
            raise SystemExit(f"Graph successors differ at {m}: {successors}")
    if seen != wanted.keys() or fired != transitions:
        raise SystemExit("Unreachable marking or dead transition in editor net")
    print(f"Editor net matches all {len(expected)} CPU markings plus one observation sink. "
          f"All {len(fired)} transitions reachable.")





def main():
    subprocess.run(["kleis", "--version"], check=True)
    check(THEORY, 19)
    check(NEGATIVE, 7, negative=True)
    print("19 proofs passed, 7 false witnesses disproved")
    source = THEORY.read_text()
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        copy = tmp / THEORY.name
        copy.write_text(source)
        explore(tmp)
        for old, new, law in [
            ("saved = target", "true", "KE18"),
            ("if ready then 2 else 5", "if ready then 2 else 10", "KE02"),
            ("if rescue then 8 else 9", "if rescue then 8 else 5", "KE04"),
            ("if ready ∧ bound then", "if ready then", "KE05"),
            ("ke_ready(kernel_rx,kernel_stack,kernel_domain)",
             "ke_ready(user_rx,kernel_stack,kernel_domain)", "KE07"),
        ]:
            if source.count(old) != 1:
                raise SystemExit(f"Mutation target changed: {old}")
            copy.write_text(source.replace(old, new))
            check(copy, 19, mutation=law)
            print(f"{law} detected mutation: {new}")


if __name__ == "__main__":
    main()

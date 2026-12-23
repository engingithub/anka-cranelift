"""FM13. Check the lock-order experiment and compose FM11 with FM12."""
from collections import deque
from functools import lru_cache
from itertools import product
from pathlib import Path
import runpy
import shutil
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/migration_contention.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name


def load(name):
    return runpy.run_path(str(ROOT / "scripts" / (name + ".py")))


ADMIT = load("check-migration-admission")
PUBLISH = load("check-migration-publish")
PMARKS, PROWS = PUBLISH["contract"]()


def require(ok, diagnostic):
    if not ok:
        raise ValueError(diagnostic)


def lock_order():
    # Each mover's local status implies its resource holdings. Compare
    # this independent automaton with every enabled arc of the editor net.
    states = ["start"]
    marks, rows = [], []
    for state in states:
        if state == "start":
            mark = {"start"}
            out = {"ordered": ("A_wait", "B_wait"), "mixed": ("A_wait", "B_invert")}
        elif state == "end":
            mark, out = {"observed"}, {}
        else:
            a, b = state
            mark, out = {a, b}, {}
            dest = a not in ("A_reserved", "A_copy") and b not in ("B_reserved", "B_copy")
            engine = a != "A_copy" and b not in ("B_copy", "B_engine")
            if dest:
                mark.add("destination")
                if a == "A_wait":
                    out["reserve_A"] = ("A_reserved", b)
                if b == "B_wait":
                    out["reserve_B"] = (a, "B_reserved")
                if b == "B_engine":
                    out["take_destination_B"] = (a, "B_copy")
            if engine:
                mark.add("engine")
                if a == "A_reserved":
                    out["copy_A"] = ("A_copy", b)
                if b == "B_reserved":
                    out["copy_B"] = (a, "B_copy")
                if b == "B_invert":
                    out["take_engine_B"] = (a, "B_engine")
            if a == "A_copy":
                out["finish_A"] = ("A_done", b)
            if b == "B_copy":
                out["finish_B"] = (a, "B_done")
            if state == ("A_done", "B_done"):
                out["observe"] = "end"
        for target in out.values():
            if target not in states:
                states.append(target)
        marks.append(frozenset(mark))
        rows.append({action: states.index(t) for action, t in out.items()})
    require(states[-1] == "end", states)
    check_editor_net(GRAPH, marks, rows.__getitem__, "start", ["observe"])
    for branch in ("mixed", "ordered"):
        queue = deque([(rows[0][branch], [branch])])
        blocked = []
        while queue:
            i, path = queue.popleft()
            require(len(path) <= 8, path)
            if not rows[i] and states[i] != "end":
                blocked.append((states[i], path))
            for action, target in rows[i].items():
                queue.append((target, path + [action]))
        require(len(blocked) == (2 if branch == "mixed" else 0), blocked)
        require(all(s == ("A_reserved", "B_engine") for s, _ in blocked), blocked)
        print(branch, "blocked paths:", blocked)
    return marks, rows


# The open interval is summarized by every FM11 close edge. The original
# net separately checks admission/reply cycles before this atomic action.
CLOSE = {}
for c, d in product(range(3), repeat=2):
    src = ADMIT["index"](0, c, d)
    CLOSE[f"close{c}{d}"] = ADMIT["edges"](src)["close"]


@lru_cache(None)
def local(s):
    if s == "pending":
        return CLOSE
    if s == "done":
        return {}
    if s == ADMIT["READY"]:
        # Expire only before an engine accepts the command. This branch
        # cannot be used once there might be an outstanding copy.
        return dict(PROWS["start"], engine_unavailable="rollback")
    if s == ADMIT["ABORTED"]:
        # No copy was issued. Clean the reserved destination before reuse.
        return {"abort_cleanup": "rollback"}
    if isinstance(s, int):
        p, c, d = ADMIT["STATES"][s - 1]
        out = ADMIT["edges"](s)
        # Trusted isolation is an external alternative to a silent port.
        # It certifies the whole path, including previously posted writes.
        if p == 4 and d:
            out["isolate_dma"] = ADMIT["index"](p, c, 0)
        return out
    if s in ("abort", "commit"):
        return {"notify_" + s: "done"}
    return PROWS[s]


@lru_cache(None)
def height(s):
    # The composed closed-gate relation is acyclic. A recursive cycle
    # here would fail the check before any reachability result is printed.
    return max((1 + height(t) for t in local(s).values()), default=0)


def score(s, rounds):
    return sum((rounds - n - 1) * (height("pending") + 1) + height(v)
               for n, v in s[:-1]) * 2 - int(s[-1] is not None)


def needs_return(action):
    return action.startswith(("cancel_", "fence_", "ack_", "isolate_")) or action in (
        "late_fence", "finish_fenced")


def matches(expected, message):
    return expected == message and expected[1] > 0


def successors(state, pool, rounds, scenario):
    # The queue serializes ONE accepted event. Its consumer has independent
    # service and never needs a destination, the engine or the caller stack.
    # While queued, the issuer's local event is locked until delivery.
    *actors, queue = state
    allocated = sum(v not in ("pending", "done", "abort", "commit") for _, v in actors)
    engines = sum(v in ("copy", "wait") for _, v in actors)
    require(allocated <= pool and engines <= 1, state)
    for i, (n, v) in enumerate(actors):
        prefix = chr(65 + i) + str(n + 1) + "."
        if v == "pending" and allocated == pool:
            continue
        if queue and queue[0] == i:
            event = queue[2]
            require(matches((i, n + 1, event), queue), state)
            actions = {event: local(v)[event]}
        else:
            actions = local(v)
        for event, target in actions.items():
            if v == ADMIT["READY"]:
                if event == "begin" and engines:
                    continue
                if event == "engine_unavailable" and (not engines or scenario == "engine_no_escape"):
                    continue
            next_queue = queue
            name = event
            if i == 0:
                if scenario in ("reset", "silent", "frozen_stack") and event in (
                        "cancel_dma", "reply_dma", "fence_dma"):
                    continue
                if event == "isolate_dma" and (scenario == "silent" or
                        (scenario == "frozen_stack" and v not in ("pending", "done"))):
                    continue
                if scenario == "lost_ack" and event == "ack_dma":
                    continue
                if scenario in ("lost_engine", "engine_no_escape") and event in ("finish_fenced", "late_fence"):
                    continue
            if needs_return(event):
                if queue is None:
                    if scenario == "credit_taken":
                        continue
                    yield prefix + "enqueue_" + event, (*actors, (i, n + 1, event))
                    continue
                if queue[0] != i:
                    continue
                next_queue = None
                name = "deliver_" + event
            nxt = [*actors, next_queue]
            nxt[i] = (n + 1, "pending") if target == "done" and n + 1 < rounds else (n, target)
            yield prefix + name, tuple(nxt)


def progress_cases():
    # Reduction for arbitrary finite batches. With an empty return slot,
    # only the free-pool and busy-engine bits can affect a local choice.
    # With an occupied slot the consumer can always deliver. Instantiate
    # those contexts with a dummy engine holder and check mover A alone.
    todo, seen, messages = ["pending"], set(), 0
    while todo:
        v = todo.pop()
        if v in seen:
            continue
        seen.add(v)
        for event, target in local(v).items():
            require(height(target) < height(v), (v, event))
            todo.append(target)
            if needs_return(event):
                messages += 1
                valid = (0, 2, event)
                for stale in ((0, 1, event), (1, 2, event), (0, 2, "unrelated")):
                    require(not matches(valid, stale), (valid, stale))
                state = ((1, v), valid)
                actions = list(successors(state, 1, 2, "healthy"))
                require(actions == [("A2.deliver_" + event, ((1, target), None))], actions)
        for busy in (False, True):
            if busy and v in ("copy", "wait"):
                continue
            other = "copy" if busy else "done"
            state = ((0, v), (0, other), None)
            for full in (False, True):
                used = int(v not in ("pending", "done", "abort", "commit")) + int(busy)
                pool = used + int(not full)
                if not pool:
                    continue
                for mode in ("healthy", "reset"):
                    actions = [k for k, _ in successors(state, pool, 1, mode) if k.startswith("A1.")]
                    require(bool(actions) == (v != "done" and not (full and v == "pending")),
                            (state, mode, actions))
    print(f"Local progress: {len(seen)} states, {messages} delivery cases, height={height('pending')}")


def explore(pool, rounds, scenario):
    start = ((0, "pending"), (0, "pending"), None)
    paths = {start: None}
    queue = deque([start])
    stuck, count, finished = [], 0, 0
    while queue:
        s = queue.popleft()
        row = list(successors(s, pool, rounds, scenario))
        if not row:
            if s[0][1] == s[1][1] == "done" and s[2] is None:
                finished += 1
            else:
                stuck.append(s)
        for action, t in row:
            require(score(t, rounds) < score(s, rounds), (s, action, t))
            if t not in paths:
                paths[t] = s, action
                queue.append(t)
            count += 1
    require(bool(stuck) == (scenario not in ("healthy", "reset")), (scenario, stuck[:1]))
    require(finished == 1, (scenario, finished))
    for a, b, token in stuck:
        require(token is None, "blocked consumer")
        if scenario in ("silent", "frozen_stack"):
            require(isinstance(a[1], int) and ADMIT["STATES"][a[1]-1][0] == 4
                    and ADMIT["STATES"][a[1]-1][2] != 0, a)
        elif scenario == "lost_ack":
            require(a[1] == (True, False, True), a)
        elif scenario in ("lost_engine", "engine_no_escape"):
            require(a[1] == "wait", a)
    print(f"{scenario} pool={pool} rounds={rounds}: {len(paths)} states, {count} edges, {len(stuck)} blocked")
    if stuck:
        path, s = [], stuck[0]
        while paths[s]:
            s, action = paths[s]
            path.append(action)
        print("  shortest:", " -> ".join(reversed(path)))
    return stuck


def repeat(pool, rotate):
    """Find weakly fair starvation cycles under immediate resubmission.

    Ticket numbers are abstracted after validation. The pool and the
    return queue have separate turn bits. A grant passes that resource's
    turn to the other mover, including on an uncontested grant.
    """
    start = ((0, "pending"), (0, "pending"), None, 0, 0)
    todo = deque([start])
    parents = {start: None}
    rows = {}
    while todo:
        s = todo.popleft()
        candidates = list(successors(s[:3], pool, 1, "healthy"))
        # Resource 0 is a destination, 1 is the return slot.
        grants = {k: 0 if ".close" in k else 1 if ".enqueue_" in k else None
                  for k, _ in candidates}
        contenders = [{int(k[0] == "B") for k in grants if grants[k] == r} for r in (0, 1)]
        rows[s] = {}
        for action, target in candidates:
            i = int(action[0] == "B")
            r = grants[action]
            turns = list(s[3:])
            if rotate and r is not None:
                if turns[r] in contenders[r] and turns[r] != i:
                    continue
                turns[r] = 1 - i
            a, b, q = target
            t = tuple((0, "pending") if v == "done" else (n, v) for n, v in (a, b)) + (q, *turns)
            rows[s][action] = t
            if t not in parents:
                parents[t] = s, action
                todo.append(t)
        require(rows[s], s)

    # If a request starves, its finite local height eventually stops
    # decreasing. From there the other mover alone must cycle. Weak mover
    # fairness permits this only if the victim is disabled somewhere on
    # the cycle. Tarjan's algorithm checks every such component.
    results = {}
    for victim in "AB":
        stack, active, number, low, witnesses = [], set(), {}, {}, []

        def visit(s):
            low[s] = number[s] = len(number)
            stack.append(s)
            active.add(s)
            for k, t in rows[s].items():
                if k[0] == victim:
                    continue
                if t not in number:
                    visit(t)
                    low[s] = min(low[s], low[t])
                elif t in active:
                    low[s] = min(low[s], number[t])
            if low[s] != number[s]:
                return
            component = set()
            while s not in component:
                t = stack.pop()
                component.add(t)
                active.remove(t)
            if len(component) == 1 and not any(t == s and k[0] != victim for k, t in rows[s].items()):
                return
            for root in sorted(component, key=number.get):
                if not any(k[0] == victim for k in rows[root]):
                    witnesses.append((root, component))
                    break

        for s in rows:
            if s not in number:
                visit(s)
        require(bool(witnesses) != rotate, (pool, rotate, victim, len(witnesses)))
        print(f"Repeat pool={pool} rotate={rotate} {len(rows)} states, {victim} starvation SCCs={len(witnesses)}")
        results[victim] = {"starvation_sccs": len(witnesses)}
        if witnesses:
            root, component = witnesses[0]
            prefix, v = [], root
            while parents[v]:
                v, k = parents[v]
                prefix.append(k)
            paths = deque([(root, [])])
            seen = {root}
            while paths:
                v, path = paths.popleft()
                for k, t in rows[v].items():
                    if k[0] == victim or t not in component:
                        continue
                    if t == root:
                        results[victim].update(prefix=list(reversed(prefix)), cycle=path + [k])
                        print("  prefix", list(reversed(prefix)), "repeat", path + [k])
                        paths.clear()
                        break
                    if t not in seen:
                        seen.add(t)
                        paths.append((t, path + [k]))
            require("cycle" in results[victim], "missing starvation cycle")
    return {"states": len(rows), "victims": results}


def main():
    lock_order()
    progress_cases()
    ADMIT["verify"](ADMIT["GRAPH"])
    PUBLISH["verify"](PUBLISH["GRAPH"], PMARKS, PROWS)
    for pool in (1, 2):
        explore(pool, 2, "healthy")
        explore(pool, 2, "reset")
    for scenario in ("credit_taken", "silent", "lost_ack", "lost_engine", "frozen_stack"):
        explore(1, 1, scenario)
    for scenario in ("silent", "lost_ack"):
        require(all(b[1] == "done" for a, b, q in explore(2, 1, scenario)), scenario)
    require(any(b[1] == ADMIT["READY"] for a, b, q in explore(2, 1, "engine_no_escape")),
            "missing engine dependency")
    require(all(b[1] == "done" for a, b, q in explore(2, 1, "lost_engine")),
            "unissued work must be able to abort")
    for pool, rotate in product((1, 2), (False, True)):
        repeat(pool, rotate)
    check = ADMIT["check"]
    check(MODEL, 5)
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copy(MODEL, tmp)
        tests = []
        ids = list(product(range(2), (1, 2), range(2)))
        for expected, msg in product(ids, repeat=2):
            args = ",".join(map(str, expected + msg))
            tests.append(f"mc_match({args}) = {str(matches(expected, msg)).lower()}")
        cases = Path(tmp) / "cases.kleis"
        cases.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "match {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(tests)))
        check(cases, len(tests))
    print("5 Kleis obligations and 64 message checks passed")


if __name__ == "__main__":
    main()

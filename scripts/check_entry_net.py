"""Check signed unit arcs and reachable markings for the kernel protocol nets."""
from collections import deque
import json
import re
import subprocess


def fire_unit(mark, pre, post, action):
    """Fire one enabled transition of a one-safe net, retaining read arcs."""
    if not pre <= mark:
        raise ValueError(f"disabled transition {action}")
    remaining = mark - pre
    if remaining & post:
        raise ValueError(f"unsafe token duplication by {action}")
    return remaining | post


def check_editor_net(path, marks, edges, source_place, observers):
    subprocess.run(["kleis", "check", str(path)], check=True, timeout=30)
    source = path.read_text()
    if 'define graph_domain = "petri_net"' not in source:
        raise ValueError("wrong editor domain")

    def table(name):
        return json.loads(re.search(rf"define graph_{name} = (\[.*?^\])", source, re.M | re.S)[1])

    actions = {t for i in range(len(marks)) for t in edges(i)}
    places = set().union(*marks)
    initial = set()
    seen_ids = set()
    for name, template, kind, _, _, _, params in table("components"):
        expected = ("pn_transition", "Transition", []) if name in actions else (
            ("pn_source_place", "SourcePlace", [1, 0]) if name == source_place else
            ("pn_sink_place", "SinkPlace", [0, 0]) if name == "observed" else
            ("pn_place", "Place", [0, 0]))
        if name in seen_ids or (template, kind, params) != expected:
            raise ValueError(f"invalid component {name}")
        seen_ids.add(name)
        if params and params[0]:
            initial.add(name)
    if seen_ids != actions | places or initial != marks[0]:
        raise ValueError("component inventory or initial marking changed")
    pre = {a: set() for a in actions}
    post = {a: set() for a in actions}
    ids = set()
    for net, ((a, x), (b, y)), _ in table("nets"):
        if net in ids or not {x, y} <= {"left", "right", "top", "bottom"}:
            raise ValueError(f"invalid net {net}")
        ids.add(net)
        if a in places and b in actions:
            ends, place = pre[b], a
        elif a in actions and b in places:
            ends, place = post[a], b
        else:
            raise ValueError(f"invalid arc {a} -> {b}")
        if place in ends:
            raise ValueError(f"duplicate unit arc at {net}")
        ends.add(place)

    queue = deque([frozenset(initial)])
    reached = set()
    count = 0
    while queue:
        mark = queue.popleft()
        if mark in reached:
            continue
        reached.add(mark)
        expected = edges(marks.index(mark))
        enabled = {a for a in actions if pre[a] <= mark}
        if enabled != expected.keys():
            raise ValueError(f"unexpected choices at {mark}: {enabled}")
        for action in enabled:
            target = fire_unit(mark, pre[action], post[action], action)
            if (target == marks[-1]) != (action in observers):
                raise ValueError(f"CPU/observer boundary crossed by {action}")
            if target != marks[expected[action]]:
                raise ValueError(f"wrong successor for {action}: {target}")
            queue.append(target)
            count += 1
    if reached != set(marks):
        raise ValueError("unreachable marking")
    print(f"Editor: {len(reached)} markings, {count} named edges including {len(observers)} observers")

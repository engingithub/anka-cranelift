"""FM15.07. Interleave the FM15 migration net and FM15.04 retirement."""
from dataclasses import dataclass, replace
from itertools import product
import json
from pathlib import Path
import runpy
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/teardown_handoff.kleis"
M = runpy.run_path(str(ROOT / "scripts/check-migration-protocol.py"))
R = runpy.run_path(str(ROOT / "scripts/check-teardown-reclamation.py"))
require, check, call = R["require"], R["check"], R["call"]
ARCS = M["net"]()
PORTS = ("cpu", "dma")
OPS = {4:"claim", 5:"timeout", 6:"cpu_final", 7:"dma_final", 8:"isolate",
       9:"authorize", 10:"confirm", 11:"reuse", 12:"inv_cpu", 13:"inv_dma"}


@dataclass(frozen=True)
class Job:
    mark: frozenset = M["START"]
    retire: tuple = ()
    reset: int = 0  # 0 original, 1 suspended, 2 fenced and resumed
    moved: bool = False
    published: bool = False
    result: str = ""
    scrubbed: tuple = ()
    issued: tuple = (0, 0)
    settled: tuple = (0, 0)
    answered: tuple = (0, 0)
    replied: tuple = (0, 0)

    def moving(self):
        return bool(self.mark) and "open" not in self.mark

    def dead(self):
        return bool(self.retire) or "revoked" in self.mark


def bump(pair, i):
    return tuple(n + (j == i) for j, n in enumerate(pair))


def settle(s, i):
    # A reply already used this operation's outcome slot. Otherwise
    # final settlement records a terminal disposition for the issuer.
    answers = s.answered if s.answered[i] == s.issued[i] else bump(s.answered, i)
    return replace(s, settled=bump(s.settled, i), answered=answers)


def successors(s):
    if s.retire and s.retire[0] == 0:
        return {}
    row = {}
    # Independent supervisor can latch final destruction even during
    # reset. Neither it nor recovery changes the writer or result ledger.
    if not s.dead():
        row["destroy"] = replace(s, mark=M["choices"](s.mark, ARCS)["revoke"])
    if s.reset == 1:
        row["fenced_resume"] = replace(s, reset=2)
        return row
    if s.reset == 0:
        row["reset"] = replace(s, reset=1)
    if s.retire:
        for op, target in R["edges"](s.retire).items():
            t = replace(s, retire=target)
            if op in (6, 7, 8):
                t = settle(t, int(op != 6))
            if op == 10:
                t = replace(t, scrubbed=s.scrubbed + (int(s.published),))
            row["td_" + OPS[op]] = t
        return row
    if s.dead() and not s.moving():
        # Preserve both pinned and replied-but-unfenced work. No
        # migration acknowledgement can stand in for a fresh receipt.
        pins = tuple(p+"_free" not in s.mark for p in PORTS)
        row["handoff"] = replace(s, mark=frozenset(), retire=(1, *pins, False, False))
        return row
    for a, mark in M["choices"](s.mark, ARCS).items():
        if a == "revoke" or (a == "close" and s.moved):
            continue
        t = replace(s, mark=mark)
        if a.startswith("issue_"):
            i = PORTS.index(a[6:])
            if s.issued[i] >= 1 + bool(s.result):
                continue
            t = replace(t, issued=bump(s.issued, i))
        elif a.startswith("reply_"):
            i = PORTS.index(a[6:])
            t = replace(t, replied=bump(s.replied, i), answered=bump(s.answered, i))
        elif a.startswith(("fence_", "cancel_", "isolate_")):
            t = settle(t, PORTS.index(a.split("_")[1]))
        elif a == "close":
            t = replace(t, moved=True)
        elif a == "publish":
            t = replace(t, published=True)
        elif a == "scrub":
            t = replace(t, scrubbed=s.scrubbed + (int("clean_private" in s.mark),))
        elif a == "notify":
            require(not s.result, s)
            t = replace(t, result="commit" if "commit" in s.mark else "abort")
        row[a] = t
    return row


def invariant(s):
    pins = s.retire[1:3] if s.retire else tuple(p+"_free" not in s.mark for p in PORTS)
    require(all(i == n + pin and r <= i for i,n,pin,r in
                zip(s.issued, s.settled, pins, s.replied)), s)
    for j, port in enumerate(PORTS):
        require(s.settled[j] <= s.answered[j] <= s.issued[j], s)
        if s.mark:
            require(s.answered[j] == s.settled[j] + (port+"_reply" in s.mark), s)
    require(bool(s.mark) != bool(s.retire), s)
    require(s.moved == (s.moving() or bool(s.result)), s)
    if s.result:
        require(s.result == ("commit" if s.published else "abort"), s)
    if s.moving():
        require(s.published == bool(s.mark & {"published","forward","clean_old","commit"}), s)
    expected = ()
    if s.result or s.mark & {"commit","abort"}:
        expected = (int(not s.published),)
    if s.retire and s.retire[0] in (0, 5):
        expected += (int(s.published),)
    require(s.scrubbed == expected and len(set(expected)) == len(expected), s)


def search():
    start = Job()
    graph, paths = M["explore"](start, successors, set(), 100000)
    ends, examples, reset_points = 0, {}, set()
    for s, row in graph.items():
        invariant(s)
        for a, t in row.items():
            if a == "publish":
                require(not s.dead() and "decision" in s.mark and "full" in s.mark, s)
            if a == "reset":
                reset_points.add("td"+str(s.retire[0]) if s.retire else
                                 next(p for p in M["PHASES"] if p in s.mark))
            if a in ("reset", "fenced_resume"):
                require(t == replace(s, reset=s.reset+1), s)
            if s.reset == 1:
                require(a in ("destroy","fenced_resume"), s)
            if a == "handoff":
                require(s.dead() and not s.moving() and s.moved == bool(s.result), s)
            if a == "td_reuse":
                require(s.retire[0] == 5 and s.issued == s.settled, s)
            if s.dead():
                require(t.dead() and a not in ("publish","close","issue_cpu","issue_dma"), s)
        if not row:
            ends += 1
            require(s.retire and s.retire[0] == 0 and s.issued == s.settled, s)
        path = paths[s]
        if s.reset == 1 and "decision" in s.mark and not s.dead():
            examples.setdefault("reset_before_publish", path)
        if s.reset == 1 and "published" in s.mark and not s.dead():
            examples.setdefault("reset_after_publish", path)
    # Retain complete schedules for both race orders, including reset
    # at the decision boundary. Follow named edges then BFS to reuse.
    for key, prefix in list(examples.items()):
        s = start
        for a in prefix + ["destroy", "fenced_resume"]:
            s = graph[s][a]
        todo, seen = [s], {s: prefix + ["destroy","fenced_resume"]}
        for x in todo:
            if not graph[x]:
                require(x.result == ("commit" if "after" in key else "abort"), x)
                examples[key] = seen[x]
                break
            for a, t in graph[x].items():
                if t not in seen:
                    todo.append(t)
                    seen[t] = seen[x]+[a]
    require(len(examples) == 2 and all(p[-1] == "td_reuse" for p in examples.values()), examples)
    require(reset_points == set(M["PHASES"]) | {"td"+str(i) for i in range(1,6)}, reset_points)
    # Topological elimination also detects a livelock with an exit.
    incoming = dict.fromkeys(graph, 0)
    for row in graph.values():
        for t in row.values():
            incoming[t] += 1
    queue = [s for s in graph if not incoming[s]]
    for s in queue:
        for t in graph[s].values():
            incoming[t] -= 1
            if not incoming[t]:
                queue.append(t)
    require(len(queue) == len(graph) and ends, "cycle or missing completion")
    return dict(states=len(graph), edges=sum(map(len, graph.values())), ends=ends,
                reset_points=sorted(reset_points), examples=examples)


def negative_controls(examples):
    # Corrupt a real replay, one field at a time. Require the independent
    # conservation checks to reject each damaged checkpoint.
    def replay(actions):
        job = Job()
        for action in actions:
            job = successors(job)[action]
        return job

    post = examples["reset_after_publish"]
    paused = replay(post[:post.index("fenced_resume")])
    require(set(successors(paused)) == {"fenced_resume"}, paused)
    replied = replay(["issue_dma", "reply_dma", "destroy", "handoff"])
    final = successors(replied)["td_dma_final"]
    require(final.answered == replied.answered == (0, 1), final)
    done = replay(post)
    corrupt = [
        replace(paused, published=False),
        replace(paused, result="commit"),
        replace(replied, retire=(1,False,False,False,False)),
        replace(final, answered=(0,2)),
        replace(done, scrubbed=(0,0)),
        replace(done, result="abort"),
        replace(done, result=""),
    ]
    for job in corrupt:
        try:
            invariant(job)
        except ValueError:
            continue
        raise ValueError(f"accepted corrupt checkpoint {job}")
    print(f"{len(corrupt)} damaged checkpoints rejected")


def editor(examples):
    from check_entry_net import check_editor_net
    marks = [frozenset([x]) for x in
             "decision revoked forward source destination released observed".split()]
    rows = [{"reset_first":1, "publish_first":2}, {"abort_move":3}, {"commit_move":4},
            {"scrub_source":5}, {"scrub_dest":5}, {"reuse":6}, {}]
    for after in (False, True):
        prefix = "close capture copy full_copy finish"
        race = ("publish " if after else "") + "reset destroy fenced_resume"
        move = ("ack_cpu ack_dma authorize" if after else "reject") + " scrub notify handoff"
        retire = "td_claim td_inv_cpu td_inv_dma td_authorize td_confirm td_reuse"
        key = "reset_after_publish" if after else "reset_before_publish"
        require(examples[key] == " ".join((prefix, race, move, retire)).split(), key)
    check_editor_net(MODEL.parent / "graph-editor" / MODEL.name, marks,
                     rows.__getitem__, "decision", {"reuse"})


def proofs():
    check(MODEL, 7)
    tests = []
    def probe(name, args, expected):
        tests.append(("" if expected else "¬") + call(name, *args))
    for bits in product((False, True), repeat=4):
        d, x, p, f = bits
        probe("th_publish", bits, d and not (x or p) and f)
        if not f:
            tests.append(f"{call('th_owner',d,x,p)} = {1 if d else 2 if x and not p else 0}")
            probe("th_notify", (d,x,p), d and not (x or p))
    for p, f, who, seq in product((False,True), (False,True), (102,202), (0,2**64-2,2**64-1)):
        probe("th_resume", (p,f,who,102,seq), p and f and who == 102 and seq < 2**64-1)
    for p, sent, issued, side, target in product((False,True), (0,1), (17,19), (0,1), (0,1)):
        probe("th_match", (p,1,sent,19,issued,side,target),
              not p and sent == 1 and issued == 19 and side == target)
    faults = [
        ("TH01", "∧ ¬dead", ""), ("TH01", "¬paused ∧ full", "full"),
        ("TH02", "then 0 else 1", "then 1 else 0"),
        ("TH03", "if moving then", "if moving ∧ ¬dead then"),
        ("TH04", "∧ ¬released", ""),
        ("TH05", "∧ fence", ""), ("TH05", "∧ who = owner", ""),
        ("TH05", "seq < 184", "seq ≤ 184"),
        ("TH06", "∧ seq = sent", ""), ("TH06", "∧ gen = issued", ""),
        ("TH06", "∧ side = target", ""), ("TH07", "∧ ¬consumed", "")]
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "probe.kleis"
        path.write_text(f'import "{MODEL}"\n' + "".join(
            f'example "case {i}" {{ assert({expr}) }}\n' for i,expr in enumerate(tests)))
        check(path, len(tests))
        rules, laws = MODEL.read_text().split('example "TH01', 1)
        for law, old, new in faults:
            require(rules.count(old) == 1, old)
            path.write_text(rules.replace(old, new) + 'example "TH01' + laws)
            check(path, 7, mutation=law)
    print(f"7 laws, {len(tests)} probes, {len(faults)} mutations detected")


if __name__ == "__main__":
    proofs()
    result = search()
    negative_controls(result["examples"])
    editor(result["examples"])
    report = json.dumps(result, indent=2) + "\n"
    path = ROOT / "mcpur2/teardown-handoff.json"
    if sys.argv[1:] == ["--record"]:
        path.write_text(report)
    else:
        require(path.read_text() == report, "handoff evidence drift")
    print("FM15.07:", result)

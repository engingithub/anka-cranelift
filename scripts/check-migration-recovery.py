"""FM11 recovery. Check the editor experiment, then vary return capacity."""
from collections import deque
from itertools import product
from pathlib import Path
import runpy
import shutil
import tempfile

from check_entry_net import check_editor_net

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "theories/migration_recovery.kleis"
GRAPH = MODEL.parent / "graph-editor" / MODEL.name
check = runpy.run_path(str(ROOT / "scripts/check-kernel-entry.py"))["check"]


def experiment():
    # A single DMA request is outstanding at closure. The mover already
    # holds one credit. Only the safe profile has spare return capacity.
    marks = [frozenset(["start"])]
    edges = [{}]
    for safe in (False, True):
        base = len(marks)
        edges[0]["safe_close" if safe else "shared_close"] = base
        # Each pair of markings differs only by whether timeout fired.
        for status in (("pin", "proof", "idle") if safe else ("pin", "proof")):
            for late in (False, True):
                mark = {"held", status, "quarantine" if late else "drain"}
                if safe and status != "idle":
                    mark.add("return_slot")
                i = len(marks)
                out = {} if late else {"timeout": i + 1}
                if status == "pin":
                    out["final_dma"] = i + 2
                    if late:
                        out["isolation_fence"] = i + 2
                elif status == "proof" and safe:
                    out["retire"] = i + 2
                elif status == "idle":
                    out["abort" if late else "capture"] = base + 6 + int(late)
                marks.append(frozenset(mark))
                edges.append(out)
    end = len(marks) + 2
    for result in ("ready", "aborted"):
        marks.append(frozenset(["held", result]))
    marks.append(frozenset(["observed"]))
    observers = ("observe_ready", "observe_abort")
    edges.extend([{action: end} for action in observers] + [{}])
    check_editor_net(GRAPH, marks, edges.__getitem__, "start", observers)
    if [m for m, row in zip(marks[:-1], edges) if not row] != [{"held", "quarantine", "proof"}]:
        raise ValueError("unexpected deadlock")
    return marks, edges


def explore(pins, spare, recycle, dma=True, isolate=True):
    # Each issuer progresses monotonically from pinned to proof available,
    # queued, then retired. Last issuer is DMA. Queue service is internal.
    # Without recycling, retired records occupy slots until mover handoff.
    start = (False, (0,) * pins)
    paths = {start: ()}
    queue = deque([start])
    outcomes = {}
    while queue:
        state = queue.popleft()
        late, ports = state
        used = ports.count(2) + (0 if recycle else ports.count(3))
        if used > spare:
            raise ValueError("queue overflow")
        events = {}
        if not late:
            events["timeout"] = (True, ports)
        for i, stage in enumerate(ports):
            device = i == pins - 1
            next_state = (late, ports[:i] + (stage + 1,) + ports[i+1:])
            if stage == 0:
                if not device or dma:
                    events[f"final{i}"] = next_state
                if device and late and isolate:
                    events["isolate"] = next_state
            elif stage == 1 and used < spare:
                events[f"enqueue{i}"] = next_state
            elif stage == 2:
                events[f"consume{i}"] = next_state
        if all(s == 3 for s in ports):
            outcomes.setdefault("abort" if late else "ready", paths[state])
        elif not events:
            # A pending proof blocked on capacity is an internal failure
            # even if another requester is also unresponsive.
            reason = "deadlock" if 1 in ports else "external"
            outcomes.setdefault(reason, paths[state])
        for event, target in events.items():
            if sum(target[1]) + target[0] <= sum(ports) + late:
                raise ValueError("possible starvation cycle")
            if target not in paths:
                paths[target] = paths[state] + (event,)
                queue.append(target)
    return outcomes


def main():
    experiment()
    check(MODEL, 4)
    probes = []
    for pins, spare, recycle in product(range(5), range(5), (False, True)):
        result = explore(pins, spare, recycle)
        enough = spare >= (min(1, pins) if recycle else pins)
        if result.keys() != ({"ready", "abort"} if enough else {"deadlock"}):
            raise ValueError((pins, spare, recycle, result))
        probes.append(f"mr_capacity({spare+1},1,{pins},{str(recycle).lower()}) = {str(enough).lower()}")
    for dma, isolate, expected in [(False, False, {"external"}), (False, True, {"abort"}),
                                   (True, False, {"ready", "abort"})]:
        result = explore(2, 1, True, dma, isolate)
        if result.keys() != expected:
            raise ValueError(result)
        print(f"DMA final={dma}, isolation={isolate}: {result}")
    print("Two pins, one unrecycled slot:", explore(2, 1, False))
    for ack, flags in product((8, 9), product((False, True), repeat=5)):
        args = ",".join(str(v).lower() for v in flags)
        probes.append(f"mr_isolated(9,{ack},{args}) = {str(ack == 9 and all(flags)).lower()}")
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copy(MODEL, tmp)
        cases = Path(tmp) / "cases.kleis"
        cases.write_text(f'import "{MODEL.name}"\n' + "".join(
            f'example "recovery {i}" {{ assert({expr}) }}\n' for i, expr in enumerate(probes)))
        check(cases, len(probes))
    print("4 obligations, 50 capacity profiles, 3 availability scenarios, 64 isolation cases")


if __name__ == "__main__":
    main()

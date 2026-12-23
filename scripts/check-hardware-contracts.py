"""Check documentation coverage against the existing bounded models only."""
from collections import Counter
from dataclasses import fields
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
H = runpy.run_path(str(ROOT / "scripts/check-teardown-handoff.py"))
M, R = H["M"], H["R"]
MAP = ROOT / "mcpur2/hardware-contracts.md"


def inventory():
    todo = [(0, False, False, False, False)]
    retirement = set()
    for state in todo:
        for op, target in R["edges"](state).items():
            retirement.add(str(op))
            if target not in todo:
                todo.append(target)
    graph, _ = M["explore"](H["Job"](), H["successors"], set(), 100000)
    labels = set().union(*(row.keys() for row in graph.values()))
    # The handoff reuses migration labels and prefixes retirement actions.
    delegated = {"td_" + label for label in H["OPS"].values()}
    if not delegated <= labels or not set(map(str, H["OPS"])) <= retirement:
        raise ValueError("handoff retirement vocabulary drift")
    events = {"M": set(M["EVENTS"]), "T": retirement,
              "H": labels - delegated - M["EVENTS"].keys()}
    state = {key: {f.name for f in fields(cls)} for key, cls in
             (("M", M["State"]), ("T", R["Record"]), ("H", H["Job"]))}
    state["E"] = set(R["FIELDS"])
    return {3: state, 4: events}


def verify(source, expected):
    actual = {(size, key): Counter() for size, groups in expected.items() for key in groups}
    for line in source.splitlines():
        if not line.startswith("| "):
            continue
        cells = [cell.strip() for cell in line.strip("|").split("|")]
        if cells[0] not in {"M", "T", "H", "E"}:
            continue
        if any(not cell for cell in cells) or (len(cells), cells[0]) not in actual:
            raise ValueError(line)
        actual[len(cells), cells[0]].update(cells[1].split())
    for (size, key), counts in actual.items():
        wanted = Counter(expected[size][key])
        if counts != wanted:
            raise ValueError(f"{size}/{key}: missing {wanted-counts}, extra {counts-wanted}")


if __name__ == "__main__":
    source = MAP.read_text()
    expected = inventory()
    verify(source, expected)
    for old, new in [("issue_cpu issue_dma", "issue_cpu"),
                     ("phase reverse", "phase phase reverse"),
                     ("reset fenced_resume", "reset unknown")]:
        try:
            verify(source.replace(old, new), expected)
        except ValueError:
            continue
        raise ValueError(f"undetected map mutation: {old}")
    print("Covered once:", {n: {k: len(v) for k,v in group.items()}
                            for n,group in expected.items()}, "3 drift controls passed")

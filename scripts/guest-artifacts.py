"""List target library units reported by this invocation of Cargo, including cache hits."""
import csv
import json
from pathlib import Path
import sys


def report(events, target):
    units = {}
    for line in events:
        event = json.loads(line)
        if event["reason"] != "compiler-artifact":
            continue
        for filename in event["filenames"]:
            path = Path(filename)
            if path.suffix == ".rlib" and path.parent == target:
                units[path.name] = (event["target"]["name"], event["fresh"])
    return units


if __name__ == "__main__":
    work, profile = map(Path, sys.argv[1:])
    with (work / "cargo.jsonl").open() as events:
        units = report(events, profile / "anka64-unknown-none/debug/deps")
    with (work / "guest-archives.csv").open("w", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["crate", "archive", "cached"])
        for filename, (name, fresh) in sorted(units.items()):
            writer.writerow([name, filename, fresh])
    print(f"Guest target archives {len(units)} across {len({n for n, _ in units.values()})} "
          f"crate names ({sum(f for _, f in units.values())} cached)")

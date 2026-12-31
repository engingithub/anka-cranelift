"""Check the target archives from one Cargo attempt and link its hashbrown consumers."""
import argparse
import csv
import json
import os
from pathlib import Path
import runpy
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RS03 = runpy.run_path(str(ROOT / "scripts/check-rs03.py"))
UNPACK = runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["unpack"]


def extract(attempt, out):
    with (attempt / "guest-archives.csv").open() as stream:
        expected = {row["archive"] for row in csv.DictReader(stream)}
    archives = {}
    with (attempt / "cargo.jsonl").open() as stream:
        for line in stream:
            event = json.loads(line)
            if event["reason"] != "compiler-artifact":
                continue
            for filename in event["filenames"]:
                path = Path(filename)
                if path.name in expected and path.parts[-4:-1] == ("anka64-unknown-none", "debug", "deps"):
                    archives[path.name] = (path, event["target"]["name"], event["package_id"])
    if not expected or archives.keys() != expected:
        raise ValueError("Cargo report and target archive inventory disagree")
    counts = {}
    total = native = 0
    for path, crate, package in sorted(archives.values()):
        key = package.rsplit("@", 1)[-1] if crate == "hashbrown" else crate
        dest = out / (key if crate in ("alloc", "core", "hashbrown") else path.stem)
        dest.mkdir()
        n = len(UNPACK(path, dest))
        total += n
        native += int(n > 0)
        if crate in ("alloc", "core", "hashbrown"):
            counts[key] = n
    print(f"{len(archives)} archives, {native} with {total} objects, "
          f"{len(archives) - native} metadata-only. Selected members {counts}", flush=True)
    for version, count in [("0.15.5", 76), ("0.16.0", 84), ("0.16.1", 102)]:
        if counts.get(version) != count:
            raise ValueError(f"expected {count} objects for hashbrown {version}")
    if not counts.get("core") or not counts.get("alloc"):
        raise ValueError("missing guest core or alloc")


def check(attempt):
    with tempfile.TemporaryDirectory(prefix="hashbrown-") as temp:
        work = Path(temp).resolve()
        out = work / "out"
        out.mkdir()
        extract(attempt, out)
        base = RS03["BASE"]
        base["backend"](work, out)
        RS03["stage_link_tests"](work)
        probe = work / "probe"
        base["append"](probe / "src/reference/scalar_test.rs",
                       (ROOT / "compiler/rs031/hashbrown_archive.rs").read_text())
        base["run"](["cargo", "test", "--offline", "--locked", "--lib", "guest_hashbrown_archives"],
                    probe, dict(os.environ, ANKA_RS03_DIR=str(out)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("attempt", type=Path)
    check(parser.parse_args().attempt)

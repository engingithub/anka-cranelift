#!/usr/bin/env python3
"""Rebuild and verify both consumers of the sibling Anka working tree."""
import argparse
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

CL = Path(__file__).resolve().parents[1]
ANKA = CL.parent / "anka"
QEMU = CL.parent / "anka-qemu"
STATE = CL / "target/anka-sync"
SOURCES = {
    ANKA: ("Cargo.toml", "Cargo.lock", "src", "config", "userspace", "scripts", "theories", "third_party"),
    CL: ("Cargo.toml", "Cargo.lock", "src", "scripts", "theories"),
    QEMU: ("baseline.tsv", "bench", "bridge", "build.sh", "examples", "qemu", "run.sh", "src", "tests"),
}
PRODUCTS = {
    QEMU: ("build/qemu-out/qemu-system-anka64", "build/ankald.bin", "build/libanka_fabric.a",
           "build/target/release/anka-linker", "build/exit42.anka", "build/long-exit42.anka",
           "build/profile-modules",
           "build/isa.tsv", "build/anka64.decode", "build/applications.tsv", "build/applications",
           "build/frames", "build/echo.aom", "build/console_limits.aom", "build/typed_input_probe.aom"),
    CL: ("target/c03.10/main.aom", "target/c03.12/caller.aom", "target/c03.12/callee.aom",
         "target/c03.13/first.aom", "target/c03.13/second.aom", "target/c03.13/sum.aom"),
}


def files(groups):
    result = {}
    for repo, paths in groups.items():
        for item in paths:
            path = repo / item
            for f in (path.rglob("*") if path.is_dir() else [path]):
                if "__pycache__" in f.parts or f.name == ".DS_Store" or f.suffix == ".pyc":
                    continue
                if f.is_file():
                    key = f"{repo.name}/{f.relative_to(repo)}"
                    result[key] = hashlib.sha256(f.read_bytes()).hexdigest()
    return result


def inputs():
    for repo in SOURCES:
        if not repo.is_dir():
            raise RuntimeError(f"Missing sibling checkout {repo}")
    if Path(os.getenv("ANKA_SRC", ANKA)).expanduser().resolve() != ANKA.resolve():
        raise RuntimeError(f"Cargo uses {ANKA}. Unset ANKA_SRC or point it at the same tree.")
    result = files(SOURCES)
    for repo in SOURCES:
        for path in ("build.rs", "rust-toolchain", "rust-toolchain.toml", ".cargo/config.toml"):
            result.update(files({repo: [path]}))
    result["toolchain/rustc"] = subprocess.check_output(["rustc", "-vV"], cwd=CL, text=True)
    result["toolchain/cc"] = subprocess.check_output([os.getenv("CC", "cc"), "--version"], text=True)
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CFLAGS", "LDFLAGS", "QEMU_DECODER"):
        result["environment/" + key] = os.getenv(key, "")
    return result


def changed(previous, current):
    return sorted(k for k in previous.keys() | current.keys() if previous.get(k) != current.get(k))


def write_json(path, value):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")
    tmp.replace(path)


def stages(full):
    py = sys.executable
    for label, features in (("loader", []), ("loader-frames", ["--features", "qemu-frames"])):
        yield label, ANKA, ["cargo", "test", "--locked", "--release", "--lib",
                             "--target-dir", str(STATE / "loader"), *features,
                             "anka64::core::tests::frame_image::", "--", "--test-threads=1"]
    yield "qemu", QEMU, ["./build.sh"]
    yield "bench-tests", QEMU, [py, "-B", "-m", "unittest", "discover", "-s", "bench"]
    yield "cranelift", CL, ["cargo", "test", "--locked"]
    if full:
        yield "cranelift-release", CL, ["cargo", "test", "--release", "--locked"]
    yield "aom", CL, [py, "-B", "scripts/check-c03.py"] + ([] if full else ["--aom"])
    yield "orders", CL, [py, "-B", "scripts/check-c03-qemu.py"]
    yield "cc2", QEMU, [py, "-B", "bench/fixed_point.py"] + ([] if full else ["--small-only"])


def run_stage(stage, folder):
    name, cwd, cmd = stage
    log = folder / (name + ".log")
    print(f"Running {name} in {cwd.name}  {log}", flush=True)
    # Match the ordinary default build and keep inherited guest overrides out.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "PERF_", "POINT_"))}
    env.update(ANKA_SRC=str(ANKA), PYTHONDONTWRITEBYTECODE="1")
    with log.open("w") as stream:
        result = subprocess.run(cmd, cwd=cwd, env=env, stdout=stream, stderr=subprocess.STDOUT)
    text = log.read_text(errors="replace")
    ok = result.returncode == 0
    if name.startswith("loader"):
        # Cargo also exits zero for a filter that matches no tests.
        ok = ok and text.count("test anka64::core::tests::frame_image::") >= 4
    if name == "orders":
        ok = ok and text.count("guest exit 164") == 6
    if not ok:
        print("\n".join(text.splitlines()[-14:]), file=sys.stderr)
        raise RuntimeError(f"{name} failed or expected checks missing. See {log}")


def pending(previous, current, full):
    reasons = changed(previous.get("inputs", {}), current)
    if not previous:
        reasons = ["No successful synchronization yet"]
    elif full and not previous["full"]:
        reasons.append("Full verification requested")
    if previous:
        reasons.extend(changed(previous["products"], files(PRODUCTS)))
    try:
        marker = json.loads((STATE / "pending.json").read_text())
    except FileNotFoundError:
        pass
    else:
        reasons.insert(0, f"Unverified run {marker['run']} at {marker.get('stage', 'startup')}")
    return reasons


def sync(current, full=False, force=False, status=False):
    receipt = STATE / "verified.json"
    previous = json.loads(receipt.read_text()) if receipt.exists() else {}
    reasons = pending(previous, current, full)
    if not reasons and not force:
        print(f"Already verified by {previous['run']}", flush=True)
        return 0
    print("Refresh needed", *reasons[:15], sep="\n  ", flush=True)
    if status:
        return 1
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S-%f")
    folder = STATE / stamp
    folder.mkdir()
    revision = subprocess.check_output(["git", "-C", ANKA, "rev-parse", "HEAD"], text=True).strip()
    info = dict(run=stamp, full=full, revision=revision, inputs=current)
    write_json(folder / "changes.json", reasons)
    marker = STATE / "pending.json"
    write_json(marker, {"run": stamp})
    for stage in stages(full):
        write_json(marker, {"run": stamp, "stage": stage[0]})
        run_stage(stage, folder)
    info["products"] = files(PRODUCTS)
    for repo, paths in PRODUCTS.items():
        for path in paths:
            if not (repo / path).exists():
                raise RuntimeError(f"Missing product {repo / path}")
    if current != inputs():
        raise RuntimeError("Inputs changed during the run. Repeat with the stable working tree.")
    write_json(folder / "verified.json", info)
    write_json(receipt, info)
    marker.unlink()
    print(f"Verified Anka {revision[:12]} working tree with both consumers. Logs in {folder}", flush=True)
    return 0


def watch(full, interval):
    last = attempted = None
    while True:
        try:
            current = inputs()
            if current == last and current != attempted:
                attempted = current
                sync(current, full)
            last = current
        except (RuntimeError, OSError, subprocess.CalledProcessError) as error:
            print(error, file=sys.stderr, flush=True)
        time.sleep(interval)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--status", action="store_true", help="exit 1 if a refresh is needed")
    mode.add_argument("--force", action="store_true", help="rebuild even if verified")
    mode.add_argument("--watch", action="store_true", help="sync after two stable input scans")
    parser.add_argument("--interval", type=int, default=15, help="seconds between scans")
    parser.add_argument("--full", action="store_true", help="include exhaustive sweep and CC2 fixed point")
    args = parser.parse_args()
    if args.interval < 1:
        parser.error("interval must be positive")
    if args.status:
        return sync(inputs(), full=args.full, status=True)
    STATE.mkdir(parents=True, exist_ok=True)
    with (STATE / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Another Anka sync or watcher owns the build directories") from None
        if args.watch:
            return watch(args.full, args.interval)
        return sync(inputs(), args.full, args.force)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (RuntimeError, OSError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        sys.exit(2)

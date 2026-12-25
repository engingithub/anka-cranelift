"""Check the RS01 frontend boundary on the K2 nightly, without host fallback."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1] / "compiler/rs01"
TARGET = ROOT / "anka64-unknown-none.json"
RUSTC = ["rustc", "+nightly-x86_64-apple-darwin"]
REV = "e7d44143a12a526488e4f0c0d7ea8e62a4fe9354"


def run(work, *args, expected_error=None):
    result = subprocess.run([*RUSTC, *args], cwd=work, capture_output=True, text=True)
    if expected_error is None:
        if result.returncode:
            raise SystemExit(result.stderr)
    elif result.returncode <= 0 or expected_error not in result.stderr:
        raise SystemExit(f"Expected rejection {expected_error!r}, got {result.returncode}\n"
                         + result.stderr)
    return result.stdout.strip()


def check(work, options):
    if f"commit-hash: {REV}" not in run(work, "-Vv").splitlines():
        raise SystemExit(f"Expected rustc {REV}")
    flags = ["-Zunstable-options", "-Zcodegen-backend=cranelift", "--target"]
    cfg = set(run(work, *flags, TARGET, "--print", "cfg").splitlines())
    required = {'target_arch="anka64"', 'target_endian="little"', 'target_os="none"',
                'target_pointer_width="64"', 'panic="abort"'}
    atomics = {line for line in cfg if line.startswith("target_has_atomic")}
    if required - cfg or atomics:
        raise SystemExit(f"Missing cfg {required - cfg}, unexpected atomics {atomics}")

    crate = [*flags, TARGET, "--edition=2024", "--crate-type=lib"]
    source = ROOT / "scalar.rs"
    run(work, *crate, "-Zno-codegen", "--emit=mir,metadata", source)
    mir = (work / "scalar.mir").read_text()
    if ("fn choose(_1: bool, _2: u64, _3: u64) -> u64" not in mir
            or "switchInt(copy _1)" not in mir or not (work / "libscalar.rmeta").stat().st_size):
        raise SystemExit("Missing scalar branch or metadata")
    print("PASS Anka64 cfg, layout assertions, scalar MIR and metadata")

    wide = json.loads(TARGET.read_text())
    wide["target-pointer-width"] = 128
    wide["data-layout"] = wide["data-layout"].replace("p:64:64", "p:128:128")
    candidate = work / "wide.json"
    candidate.write_text(json.dumps(wide))
    run(work, *flags, candidate, "--print", "cfg",
        expected_error="unrecognized target-pointer-width 128")
    run(work, *crate, "--emit=obj", source,
        expected_error="Unrecognized architecture: anka64")
    print("Confirmed current limits on 128-bit pointers and stock cg_clif object emission")

    if options.foreign:
        run(work, *crate, "--cfg=rs01_foreign", "--emit=metadata", source)
        print("PASS scalar foreign ABI const evaluation")

    if options.core:
        sysroot = Path(run(work, "--print", "sysroot"))
        core = sysroot / "lib/rustlib/src/rust/library/core/src/lib.rs"
        # Surface compiler failures as failures, even the known foreign ABI ICE.
        run(work, *crate, "--crate-name=core", "--emit=metadata", core)
        print("PASS core metadata")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", action="store_true", help="also attempt rust-src core metadata")
    parser.add_argument("--foreign", action="store_true", help="attempt extern C const evaluation")
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), parser.parse_args())

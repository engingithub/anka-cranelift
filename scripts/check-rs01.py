"""Check RS01 on the private Anka64 frontend or reproduce the stock baseline."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1] / "compiler/rs01"
TARGET = ROOT / "anka64-unknown-none.json"
BUILD = ROOT.parents[1] / "target/rs01"
TREE = BUILD / "rust"
STAGE1 = TREE / "build/aarch64-apple-darwin/stage1/bin/rustc"
RUSTC = [STAGE1]
CORE_HASH = "f0d739cc9faaa3f8c2d8abf05dd8f8a523957e0589735560c607e0c7f25c1711"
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


def check_modes(work, crate):
    # The rustc_abi(debug) test attribute deliberately emits error diagnostics.
    proc = subprocess.run([*RUSTC, *crate, "--emit=metadata", "--error-format=json",
                           ROOT / "abi.rs"], cwd=work, capture_output=True, text=True)
    if proc.returncode != 1:
        raise SystemExit(f"Unexpected ABI probe result {proc.returncode}: {proc.stderr}")
    modes = {}
    for line in proc.stderr.splitlines():
        msg = json.loads(line)["message"]
        if msg == "aborting due to 4 previous errors":
            continue
        match = re.match(r"fn_abi_of\((\w+)\) = FnAbi", msg)
        if not match or "conv: C," not in msg:
            raise SystemExit(f"Unexpected ABI diagnostic: {msg}")
        modes[match[1]] = re.findall(r"(?:mode|arg_ext|on_stack): (\w+)", msg)
    expected = {
        "lanes": ["Direct", "Sext", "Direct", "Zext", "Direct", "None",
                  "Direct", "None", "Direct", "Sext"],
        "indirect": ["Indirect", "None", "false"] * 5,
        "floats": ["Direct", "None"] * 5,
        "empty": ["Ignore", "Ignore"],
    }
    if modes != expected:
        raise SystemExit(f"Unexpected foreign pass modes: {modes}")
    print("PASS direct float lanes including f128, extensions, forced indirect and transparent wrappers, wide values, ZSTs")


def verify_core():
    library = TREE / "library"
    core = library / "core"
    digest = hashlib.sha256()
    for path in sorted(core.rglob("*")):
        if path.is_file():
            digest.update(path.relative_to(core).as_posix().encode() + b"\0")
            digest.update(hashlib.sha256(path.read_bytes()).digest())
    if digest.hexdigest() != CORE_HASH:
        raise SystemExit("The core tree differs from the pinned source distribution")


def check_core(work, crate):
    verify_core()
    # Keep ephemeral work directories and local checkout names out of metadata.
    crate = [*crate, f"--remap-path-prefix={work.resolve()}=/rs01/build",
             f"--remap-path-prefix={ROOT}=/rs01/fixtures",
             f"--remap-path-prefix={TREE}=/rustc/{REV}"]
    library = TREE / "library"
    core = library / "core"
    run(work, *crate, "--crate-name=core", "--emit=metadata", core / "src/lib.rs")
    print("PASS unmodified core metadata", flush=True)
    core_dep = ["--extern", "core=libcore.rmeta"]
    run(work, *crate, "--crate-name=compiler_builtins", "--emit=metadata",
        "--cfg", 'feature="compiler-builtins"', *core_dep,
        library / "compiler-builtins/compiler-builtins/src/lib.rs")
    run(work, *crate, "-Zno-codegen", "--emit=metadata,mir", *core_dep, "--extern",
        "compiler_builtins=libcompiler_builtins.rmeta", ROOT / "consumer.rs")
    if "NonZero::<u64>::new(const 42_u64)" not in (work / "consumer.mir").read_text():
        raise SystemExit("Missing target core use in consumer MIR")
    out = BUILD / "metadata"
    out.mkdir(exist_ok=True)
    names = ["libcore.rmeta", "libcompiler_builtins.rmeta", "libconsumer.rmeta", "consumer.mir"]
    for name in names:
        if not (work / name).stat().st_size:
            raise SystemExit(f"Empty output {name}")
        shutil.copyfile(work / name, out / name)
    (out / "SHA256SUMS").write_text("".join(
        f"{hashlib.sha256((out / name).read_bytes()).hexdigest()}  {name}\n" for name in names))
    print("PASS compiler_builtins metadata and no_std consumer", out)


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
        check_modes(work, crate)

    if options.core:
        if options.stock:
            sysroot = Path(run(work, "--print", "sysroot"))
            core = sysroot / "lib/rustlib/src/rust/library/core/src/lib.rs"
            run(work, *crate, "--crate-name=core", "--emit=metadata", core)
        else:
            check_core(work, crate)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", action="store_true", help="check core and consume its target metadata")
    parser.add_argument("--foreign", action="store_true", help="check extern C evaluation and ABI modes")
    parser.add_argument("--stock", action="store_true", help="reproduce the unpatched RS01.1 baseline")
    options = parser.parse_args()
    if options.stock:
        RUSTC = ["rustc", "+nightly-x86_64-apple-darwin"]
    elif not STAGE1.is_file():
        raise SystemExit("Build the private stage-1 compiler with bash scripts/build-rs01.sh")
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), options)

"""Build a private cg_clif, compile the current Anka library, and test its K2 AOM."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/k2"
BUILD = ROOT / "target/k2"
ANKA = ROOT.parent / "anka"
HOST = "x86_64-apple-darwin"
PIN = runpy.run_path(str(ROOT / "scripts/audit-native-kernel.py"))
TOOLCHAIN = PIN["TOOLCHAIN"]
DEV_HASH = "2df718a0f80af0567b980736cea46dc70d6f7ea55d332d50ccd2c2553fa4fe12"
NAME = "encode_wait_result"


def edit(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise RuntimeError(f"unexpected source boundary at {path}: {old}")
    path.write_text(text.replace(old, new))


def run(cmd, cwd, env=None):
    result = subprocess.run(cmd, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT)
    if result.returncode:
        print(result.stdout[-5000:])
        raise SystemExit(f"failed: {cmd[0]} in {cwd}")
    for line in result.stdout.splitlines():
        if line.startswith(("PASS:", "test result:", "test guest::aom::wait_tests::")):
            print(line, flush=True)
    return result.stdout


def compiler_source(work, archive):
    if PIN["REV"] not in subprocess.check_output(["rustc", TOOLCHAIN, "-Vv"], text=True):
        raise SystemExit(f"expected {PIN['REV']}")
    installed = Path(subprocess.check_output(
        ["rustc", TOOLCHAIN, "--print", "sysroot"], text=True).strip())
    sysroot = installed
    if archive:
        if hashlib.sha256(archive.read_bytes()).hexdigest() != DEV_HASH:
            raise SystemExit("unexpected rustc-dev archive digest")
        sysroot = work / "sysroot"
        sysroot.mkdir()
        run(["tar", "-xf", str(archive.resolve()), "-C", str(sysroot),
             "--strip-components", "2", f"rustc-dev-nightly-{HOST}/rustc-dev/lib"], work)
        # Overlay rustc-dev privately with the installed matching std libraries.
        lib = Path("lib/rustlib") / HOST / "lib"
        for src in (installed / lib).iterdir():
            dst = sysroot / lib / src.name
            if not dst.exists():
                dst.symlink_to(src)
    source = sysroot / "lib/rustlib/rustc-src/rust/compiler/rustc_codegen_cranelift"
    if not source.is_dir():
        raise SystemExit("supply the matching rustc-dev archive with --rustc-dev")
    shutil.copytree(source, work / "cg")
    return dict(os.environ, RUSTFLAGS=f"--sysroot={sysroot} -L{installed}/lib -Awarnings")


def prepare(work, schedule=False):
    # The exact same patched codegen must supply the Function type for both crates.
    probe = work / "probe"
    probe.mkdir()
    runpy.run_path(str(ROOT / "scripts/check-c03.py"))["prepare"](probe)
    src = probe / "src"
    (src / "main.rs").rename(src / "lib.rs")
    edit(src / "lib.rs", "mod guest;", "mod guest;\npub use guest::aom::wait::emit_wait;")
    edit(src / "reference/aom.rs", "mod sum;", '''mod sum;
#[path="wait.rs"]
pub mod wait;
#[cfg(test)]
#[path="wait_tests.rs"]
mod wait_tests;''')
    shutil.copyfile(FILES / "wait.rs", src / "reference/wait.rs")
    shutil.copyfile(FILES / "tests.rs", src / "reference/wait_tests.rs")
    # The native oracle is private to the temporary reference CPU build.
    with (probe / "anka/src/anka64/os.rs").open("a") as out:
        out.write("\npub fn wait_reference(r: &ProcessResult) -> (u64,u64) {encode_wait_result(r)}\n")
    cg = work / "cg"
    manifest = cg / "Cargo.toml"
    edit(manifest, "[dependencies]", '[dependencies]\nanka-vcode-probe = {path="../probe"}')
    edit(manifest, '"all-native-arch"', '"x86", "riscv64"')
    for crate in ("codegen", "frontend", "module", "native", "jit", "object"):
        edit(manifest, f'#cranelift-{crate} = {{ path = "../wasmtime/',
             f'cranelift-{crate} = {{ path = "../probe/wasmtime/')
    with manifest.open("a") as out:
        out.write("\n[profile.dev]\ndebug=0\n[profile.dev.package.anka]\nopt-level=1\n")
    shutil.copyfile(FILES / "Cargo.lock", cg / "Cargo.lock")
    point = "    verify_func(tcx, &clif_comments, &func);"
    edit(cg / "src/base.rs", point, point + '\n    include!("anka_hook.rs");')
    shutil.copyfile(FILES / "hook.rs", cg / "src/anka_hook.rs")

    if schedule:
        edit(cg / "src/base.rs", point, point + '\n    include!("schedule_hook.rs");')
        shutil.copyfile(FILES / "schedule_hook.rs", cg / "src/schedule_hook.rs")
        edit(src / "lib.rs", "mod guest;", "mod guest;\npub use guest::aom::schedule::emit_schedule;")
        with (src / "reference/aom.rs").open("a") as mod:
            mod.write('\n#[path="schedule.rs"] pub mod schedule;\n'
                      '#[cfg(test)] #[path="schedule_tests.rs"] mod schedule_tests;\n')
        for name in ("schedule.rs", "schedule_tests.rs"):
            shutil.copyfile(FILES / name, src / "reference" / name)


def controls(work, backend, original):
    # Only the controls use source slices. The published AOM comes from cargo
    # rustc --lib on the actual Anka project below.
    def item(prefix):
        start = original.index(prefix)
        return original[start:original.index("\n}", start) + 2]

    enum = item("pub enum ProcessResult")
    function = item("fn encode_wait_result(")
    changed = function.replace("Forced => (3, 0)", "Forced => (7, 0)")
    if changed == function:
        raise RuntimeError("refresh the result mutation for the current kernel")
    for name, body, expected in [
        ("original", function, None),
        ("changed", changed, None),
        ("integer", "fn encode_wait_result(x:u64)->(u64,u64){(x,0)}", "expected a shared"),
        ("missing_match", "fn encode_wait_result(_: &ProcessResult)->(u64,u64){(0,0)}",
         "unsupported wait control flow"),
    ]:
        stage = work / name
        stage.mkdir()
        (stage / "anka.rs").write_text(
            '#![no_std]\npub mod anka64 {pub mod os {\n' + enum
            + '\n#[unsafe(no_mangle)]\n' + body + '\n}}\n')
        r = subprocess.run(["rustc", TOOLCHAIN, backend, "--edition", "2024",
                            "--crate-type", "lib", "-Cpanic=abort", "--emit=obj", "anka.rs"],
                           cwd=stage, env=dict(os.environ, ANKA_WAIT_DIR=str(stage)),
                           capture_output=True, text=True)
        result = stage / f"{NAME}.aom"
        if expected:
            if r.returncode == 0 or expected not in r.stderr or result.exists():
                raise RuntimeError(f"failed rejection control {name}: {r.stderr}")
        elif r.returncode or (result.read_bytes() == (work / "out" / result.name).read_bytes()) != (name == "original"):
            raise RuntimeError(f"failed code generation control {name}: {r.stderr}")
    print("PASS: isolated source matches, changed tag changes AOM, scalar forgery and missing match rejected")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path, help="pinned rustc-dev tar.xz for a private sysroot")
    parser.add_argument("--schedule", action="store_true", help="also compile Process::is_schedulable")
    args = parser.parse_args()
    BUILD.mkdir(parents=True, exist_ok=True)
    original = ANKA / "src/anka64/os.rs"
    source = original.read_text()
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        work = Path(tmp)
        out = work / "out"
        out.mkdir()
        env = compiler_source(work, args.rustc_dev)
        prepare(work, args.schedule)
        print("Building private rustc_codegen_cranelift and C03", flush=True)
        run(["cargo", TOOLCHAIN, "build", "--locked", "--offline"], work / "cg", env)
        backend = f"-Zcodegen-backend={work}/cg/target/debug/librustc_codegen_cranelift.dylib"
        output_env = dict(os.environ, ANKA_WAIT_DIR=str(out))
        if args.schedule:
            output_env["ANKA_SCHEDULE_DIR"] = str(out)
        print("Compiling the full local Anka library", flush=True)
        run(["cargo", TOOLCHAIN, "rustc", "--lib", "--locked", "--offline",
             "--manifest-path", str(ANKA / "Cargo.toml"), "--target-dir", str(work / "kernel"),
             "--", backend, "-Cpanic=abort", "-Cdebuginfo=0", "--emit=obj"], work, output_env)
        binary = out / f"{NAME}.aom"
        if not binary.is_file():
            raise SystemExit("rustc did not emit the selected function")
        controls(work, backend, source)
        artifacts = [f"{NAME}.{suffix}" for suffix in ("asm", "clif", "aom")]
        if args.schedule:
            runpy.run_path(str(FILES / "schedule_controls.py"))["check"](
                work, TOOLCHAIN, backend, source)
            runpy.run_path(str(FILES / "oracle.py"))["install"](work / "probe/anka/src/anka64")
            results = run(["cargo", "test", "--offline", "--locked", "--lib", "schedule_tests",
                           "--", "--nocapture"], work / "probe", output_env)
            if "1 passed; 0 failed" not in results:
                raise SystemExit("missing scheduling results")
            artifacts.extend(["is_schedulable.aom", "is_schedulable.clif", "is_schedulable.asm",
                              "schedule-caller.aom", "predicate-first.bin", "process-first.bin",
                              "schedule.tsv"])
        log = run(["cargo", "test", "--offline", "--locked", "--lib", "wait_tests",
                   "--", "--nocapture"], work / "probe", output_env)
        if "2 passed; 0 failed" not in log or source != original.read_text():
            raise SystemExit("missing execution tests or os.rs changed during the build")
        for name in artifacts:
            artifact = out / name
            artifact.replace(BUILD / artifact.name)
    data = (BUILD / binary.name).read_bytes()
    print(f"Verified {BUILD/binary.name} ({len(data)} bytes, SHA-256 {hashlib.sha256(data).hexdigest()})")


if __name__ == "__main__":
    main()

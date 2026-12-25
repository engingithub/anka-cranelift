"""Build Xous abort_internal with the private K2 compiler and replay on standalone TCG."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/xous"
K2 = runpy.run_path(str(ROOT / "scripts/check-wait.py"))
TOOLCHAIN = K2["TOOLCHAIN"]
QEMU = ROOT.parent / "anka-qemu"
KERNEL = ROOT / "docs/evidence/k4p/kernel.bin"
BINDING = """#![no_std]
unsafe extern "Rust" {
    #[link_name = "anka_sys_exit"]
    safe fn exit(code: u32) -> !;
}
#[unsafe(no_mangle)]
"""


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source():
    sysroot = subprocess.check_output(["rustc", TOOLCHAIN, "--print", "sysroot"], text=True)
    pal = Path(sysroot.strip()) / "lib/rustlib/src/rust/library/std/src/sys/pal/xous/mod.rs"
    text = pal.read_text()
    bodies = re.findall(r"^pub fn abort_internal\(\) -> ! \{[^{}]*\}", text, re.M)
    if len(bodies) != 1 or "use crate::os::xous::ffi::exit;" not in text:
        raise SystemExit("Review Xous PAL source and exit binding")
    return pal, BINDING + bodies[0] + "\n"


def compile_cases(work, out):
    pal, original = source()
    if original.count("exit(101)") != 1:
        raise SystemExit("Review changed Xous abort status")
    (out / "xous-mod.sha256").write_text(f"{digest(pal)}  std/src/sys/pal/xous/mod.rs\n")
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    for name, src, error in [
        ("original", original, None),
        ("changed", original.replace("exit(101)", "exit(73)"), None),
        ("wrong-symbol", original.replace("anka_sys_exit", "other_exit"), "wrong exit binding"),
        ("wrong-type", original.replace("code: u32", "code: u64"), "exit(u32) -> !"),
        ("too-large", original.replace("exit(101)", "exit(131072)"), "MOVI constant"),
    ]:
        case = out / name if error is None else work / name
        case.mkdir()
        (case / "input.rs").write_text(src)
        result = subprocess.run(["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}",
                                 "--edition=2024", "--crate-name=xous_pal", "--crate-type=lib",
                                 "-Cpanic=abort", "--emit=obj", "-o", work / "host.o", "input.rs"],
                                cwd=case, env=dict(os.environ, ANKA_XOUS_DIR=str(case)),
                                capture_output=True, text=True)
        emitted = (case / "abort_internal.aom").is_file()
        if error is None:
            if result.returncode or not emitted:
                raise SystemExit(f"Failed to emit {name}: {result.stderr}")
        elif result.returncode != 1 or emitted or error not in result.stderr:
            raise SystemExit(f"Unexpected rejection result for {name}: {result.stderr}")
        print("PASS", name, error or "emitted", flush=True)


def replay(out):
    board = runpy.run_path(str(QEMU / "qemu/check-standalone.py"))
    board["check_link"]()
    kernel_hash = digest(KERNEL)
    if kernel_hash != "c2416c0b411200ac14dc17b88acbdada248d92ad0ae48f66bf19cec37536b0f2":
        raise SystemExit("Review K4P supervisor change")
    (out / "machine.sha256").write_text(
        f"{kernel_hash}  kernel.bin\n{digest(board['EXE'])}  qemu-system-anka64\n")
    for name, status in [("original", 101), ("changed", 73)]:
        case = out / name
        for quantum, interrupts in [(0, 0), (1, 10)]:
            env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
            env.update(ANKA_PROTECTED_JOBS="1", ANKA_ENTRY="0", ANKA_CODE_SIZE="44",
                       ANKA_R8="41", ANKA_R9="81", ANKA_SECOND_R8="42", ANKA_SECOND_R9="82",
                       ANKA_QUANTUM=str(quantum), ANKA_SUPERVISOR=str(KERNEL))
            trace = subprocess.check_output(
                [board["EXE"], "-M", "anka64-linked", "-cpu", "anka64", "-accel", "tcg",
                 "-display", "none", "-nodefaults", "-kernel", case / "user.bin"],
                env=env, text=True, timeout=15)
            rows = trace.splitlines()
            for slot in (1, 2):
                expected = [
                    f"USER {slot}:0:0:0:0 b0000000", f"USER {slot}:4:0:1:0 c8000003",
                    f"USER {slot}:16:0:1:8 b0000001", f"USER {slot}:20:0:2:8 {0x58400000 | status:08x}",
                    f"USER {slot}:24:0:2:8 58000000", f"USER {slot}:28:0:2:8 e4000000",
                    f"TRAP {slot} {status} 0 0",
                ]
                actual = [r for r in rows if r.startswith((f"USER {slot}:", f"TRAP {slot} "))]
                if actual != expected:
                    raise SystemExit(f"Wrong execution path for {slot}: {actual}")
            if rows[-1] != f"EXITP {interrupts} {status} {status}":
                raise SystemExit(f"Unexpected supervisor outcome: {rows[-1]}")
            (case / f"qemu-q{quantum}.txt").write_text(trace)
            print("PASS", name, rows[-1])


def build(work, archive, out):
    env = K2["compiler_source"](work, archive)
    K2["prepare"](work)
    cg = work / "cg"
    probe = work / "probe"
    src = probe / "src"
    K2["edit"](src / "lib.rs", "mod guest;", "mod guest;\npub use guest::aom::abort::emit_abort;")
    with (src / "reference/aom.rs").open("a") as f:
        f.write('\n#[path="abort.rs"] pub mod abort;\n#[cfg(test)] #[path="link.rs"] mod xous_link;\n')
    for name in ("abort.rs", "link.rs"):
        shutil.copyfile(FILES / name, src / "reference" / name)
    point = 'include!("anka_hook.rs");'
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("xous_hook.rs");')
    shutil.copyfile(FILES / "hook.rs", cg / "src/xous_hook.rs")
    print("Building private cg_clif with the C03 Wasmtime patch", flush=True)
    K2["run"](["cargo", TOOLCHAIN, "build", "--offline", "--locked"], cg, env)
    compile_cases(work, out)
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "link_xous_abort",
                     "--", "--nocapture"], probe, dict(os.environ, ANKA_PAL_LINK=str(out)))
    if "1 passed; 0 failed" not in log:
        raise SystemExit("Missing guest linker test")
    replay(out)
    (out / "SHA256SUMS").write_text("".join(
        f"{digest(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file()
    ))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path, help="matching rustc-dev archive for K2")
    parser.add_argument("--out", type=Path, default=ROOT / "target/xous-abort")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        out = work / "out"
        out.mkdir()
        build(work, args.rustc_dev, out)
        shutil.copytree(out, args.out, dirs_exist_ok=True)
        print("Verified artifacts:", args.out)

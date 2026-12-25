"""Build Motor PAL leaves through private K2 cg_clif and replay on K3/K4P."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/motor"
XOUS = ROOT / "compiler/xous"
WRITE = runpy.run_path(str(ROOT / "scripts/check-xous-stdout.py"))
K2 = WRITE["K2"]
TOOLCHAIN = K2["TOOLCHAIN"]
KERNEL = ROOT / "docs/evidence/k4p/kernel.bin"
NAMES = ("stdout_write", "motor_exit", "abort_internal")
sha = WRITE["sha"]


# Declarations mirror moto-rt 0.15.2. These symbols mark the Anka service
# boundary. The host never links a Motor vDSO or executes these bindings.
def source():
    sysroot = subprocess.check_output(["rustc", TOOLCHAIN, "--print", "sysroot"], text=True)
    sys = Path(sysroot.strip()) / "lib/rustlib/src/rust/library/std/src/sys"
    pal = (sys / "pal/motor/mod.rs").read_text()
    os_src = (sys / "pal/motor/os.rs").read_text()
    io_src = (sys / "stdio/motor.rs").read_text()
    def item(text, name):
        start = text.index(name)
        return text[start:text.index("\n}", start)+2] + "\n"
    return """#![feature(core_intrinsics)]
#![allow(internal_features)]
use std::io;
mod moto_rt {
    pub type ErrorCode = u16;
    pub type RtFd = i32;
    pub const FD_STDOUT: RtFd = 1;
    pub mod fs {
        use super::{ErrorCode, RtFd};
        unsafe extern "Rust" {
            #[link_name = "anka_motor_write"]
            pub safe fn write(fd: RtFd, buf: &[u8]) -> Result<usize, ErrorCode>;
            pub safe fn flush(fd: RtFd) -> Result<(), ErrorCode>;
        }
    }
    pub mod process {
        unsafe extern "Rust" {
            #[link_name = "anka_motor_exit"]
            pub safe fn exit(code: i32) -> !;
        }
    }
}
""" + item(pal, "pub(crate) fn map_motor_error").replace("crate::io", "std::io") + \
        "pub struct Stdout {}\n" + item(io_src, "impl io::Write for Stdout").replace(
            "    fn write(", '    #[unsafe(export_name = "stdout_write")]\n    fn write(') + \
        '#[unsafe(no_mangle)]\n' + item(pal, "pub fn abort_internal") + \
        '#[unsafe(export_name = "motor_exit")]\n' + item(os_src, "pub fn exit(")


def compile_cases(work, out, src):
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    for name, text in [
        ("original", src),
        ("wrong-fd", src.replace("FD_STDOUT: RtFd = 1", "FD_STDOUT: RtFd = 2")),
        ("wrong-slice", src.replace("FD_STDOUT, buf", "FD_STDOUT, &[]")),
        ("constant-exit", src.replace("process::exit(code)", "process::exit(42)")),
        ("loop-instead-of-abort", src.replace("core::intrinsics::abort();", "loop {}")),
    ]:
        case = out if name == "original" else work / name
        case.mkdir()
        (case / "motor_pal.rs").write_text(text)
        result = subprocess.run(["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}",
                                 "--edition=2024", "--crate-type=lib", "-Cpanic=abort",
                                 "--emit=obj", "-o", work / "host.o", "motor_pal.rs"],
                                cwd=case, env=dict(os.environ, ANKA_MOTOR_DIR=str(case)),
                                capture_output=True, text=True)
        emitted = {p.stem for p in case.glob("*.aom")}
        if name == "original":
            if result.returncode or emitted != set(NAMES):
                raise SystemExit(f"Missing Motor AOMs: {result.stderr}")
        elif result.returncode != 1 or "Anka64 " not in result.stderr or emitted:
            raise SystemExit(f"Unexpected control result: {name} {result.stderr}")
        print("PASS", name, sorted(emitted) or "rejected", flush=True)


def terminals(out, exit_name="motor_exit"):
    exe = WRITE["QEMU"] / "build/standalone/out/qemu-system-anka64"
    if sha(KERNEL) != "c2416c0b411200ac14dc17b88acbdada248d92ad0ae48f66bf19cec37536b0f2":
        raise SystemExit("Review K4P supervisor")
    rows = []
    for name, size, label, a, b in [
        ("abort_internal", 44, "abort", 41, 42),
        (exit_name, 64, "codes", 42, 73),
        (exit_name, 64, "boundary", 0, 0xffffffff),
    ]:
        folder = out / name
        statuses = (101, 101) if label == "abort" else (a, b)
        for q in (0, 1):
            env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
            env.update(ANKA_PROTECTED_JOBS="1", ANKA_ENTRY="0", ANKA_CODE_SIZE=str(size),
                       ANKA_R8=str(a), ANKA_R9="81", ANKA_SECOND_R8=str(b), ANKA_SECOND_R9="82",
                       ANKA_QUANTUM=str(q), ANKA_SUPERVISOR=str(KERNEL))
            trace = subprocess.check_output(
                [exe, "-M", "anka64-linked", "-cpu", "anka64", "-accel", "tcg",
                 "-display", "none", "-nodefaults", "-kernel", folder / "user.bin"],
                env=env, text=True, timeout=15)
            lines = trace.splitlines()
            irqs = q * (10 if label == "abort" else 20)
            traps = sorted(line for line in lines if line.startswith("TRAP "))
            if traps != [f"TRAP {i} {v} 0 0" for i, v in enumerate(statuses, 1)] or (
                    lines[-1] != f"EXITP {irqs} {statuses[0]} {statuses[1]}"):
                raise SystemExit(f"Bad PAL terminal outcome: {traps} {lines[-1]}")
            path = f"{name}/{label}-q{q}.txt"
            (out / path).write_text(trace)
            rows.append(f"{path} {size} {a} {b} {q} {irqs} {statuses[0]} {statuses[1]}\n")
            print("PASS QEMU", label, lines[-1])
    (out / "terminal.tsv").write_text("".join(rows))
    with (out / "machine.sha256").open("a") as f:
        f.write(f"{sha(KERNEL)}  k4p/kernel.bin\n")


def build(work, archive, out):
    src = source()
    if hashlib.sha256(src.encode()).hexdigest() != "bf2b4667fb0506207fc1f1c83d561491b983223487dda13c104c1694442ba86d":
        raise SystemExit("Review Motor PAL or binding drift")
    env = K2["compiler_source"](work, archive)
    K2["prepare"](work)
    probe, cg = work / "probe", work / "cg"
    ref = probe / "src/reference"
    K2["edit"](probe / "src/lib.rs", "mod guest;", "mod guest;\npub use guest::aom::motor::emit_motor;")
    with (ref / "aom.rs").open("a") as f:
        for path, module, test in [
            (XOUS / "stdout.rs", "stdout", False), (XOUS / "abort.rs", "abort", False),
            (FILES / "lower.rs", "motor", False), (FILES / "link.rs", "motor_link", True),
            (XOUS / "stdout_link.rs", "stdout_link", True),
        ]:
            shutil.copyfile(path, ref / f"{module}.rs")
            if test:
                f.write("\n#[cfg(test)]")
            f.write(f'\n#[path="{module}.rs"] mod {module};\n' if test else
                    f'\n#[path="{module}.rs"] pub mod {module};\n')
    point = 'include!("anka_hook.rs");'
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("motor_hook.rs");')
    shutil.copyfile(FILES / "hook.rs", cg / "src/motor_hook.rs")
    (cg / "src/motor_input.rs").write_text(src)
    print("Building Motor cg_clif with C03 Wasmtime", flush=True)
    K2["run"](["cargo", TOOLCHAIN, "build", "--offline", "--locked"], cg, env)
    compile_cases(work, out, src)
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "--",
                     "link_motor_terminal", "link_xous_stdout", "--nocapture"],
                    probe, dict(os.environ, ANKA_MOTOR_DIR=str(out), ANKA_STDOUT_DIR=str(out)))
    if "2 passed; 0 failed" not in log:
        raise SystemExit("Missing guest linker tests")
    WRITE["replay"](out)
    terminals(out)
    target = work / "machine"
    subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                    ROOT / "mcpur2/Cargo.toml", "--lib", "--target-dir", target], check=True)
    for path in (XOUS / "stdout_compare.rs", FILES / "compare.rs"):
        subprocess.run(["rustc", "--edition=2021", path, "--extern",
                        f"mcpur2={target}/debug/libmcpur2.rlib", "-o", work / "compare"], check=True)
        subprocess.run([work / "compare", out], cwd=ROOT, check=True)
    (out / "SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file()
    ))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "target/motor-pal")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        build(stage, args.rustc_dev, stage / "out")
        shutil.copytree(stage / "out", args.out, dirs_exist_ok=True)
        print("Verified artifacts:", args.out)

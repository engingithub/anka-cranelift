"""Build unsupported PAL leaves through private K2 cg_clif and replay on K2/K4P."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/unsupported"
WRITE = runpy.run_path(str(ROOT / "scripts/check-xous-stdout.py"))
K2 = WRITE["K2"]
TOOLCHAIN = K2["TOOLCHAIN"]
KERNEL = ROOT / "docs/evidence/k4p/kernel.bin"
ERRORS = {"fs_exists", "fs_unlink", "getcwd", "current_exe", "lookup_host",
          "hostname", "pipe", "process_output"}
TERMINAL = {"exit", "abort_internal", "sleep", "instant_now"}
NAMES = ERRORS | TERMINAL | {"yield_now", "cleanup", "current_os_id", "available_parallelism",
                             "errno", "is_interrupted", "stdin_read", "stdout_write", "stdout_flush"}
sha = WRITE["sha"]


def source(*, anka=False):
    sysroot = subprocess.check_output(["rustc", TOOLCHAIN, "--print", "sysroot"], text=True)
    sys = Path(sysroot.strip()) / "lib/rustlib/src/rust/library/std/src/sys"

    def item(path, signature):
        text = (sys / (path + ".rs")).read_text()
        start = text.index(signature)
        end = text.index("}", start)
        return text[start:end+1] + "\n"

    def export(name, body):
        return f'#[unsafe(export_name = "pal_{name}")]\n' + body

    common = "pal/unsupported/common"
    os = "pal/unsupported/os"
    thread = "thread/unsupported"
    io = (sys / "stdio/unsupported.rs").read_text()
    src = """#![feature(core_intrinsics, never_type)]
#![allow(internal_features)]
use std::{io, io as std_io, num::NonZero, path::{Path, PathBuf}, time::Duration};
use std::process::{Command, ExitStatus};
pub struct LookupHost(!);
pub struct Pipe(!);
pub struct Instant(Duration);
"""
    if anka:
        src = src[src.index("use std::"):]
    src += "#[inline(always)]\n" + item(common, "pub fn unsupported<T>")
    src += "#[inline(always)]\n" + item(common, "pub fn unsupported_err()")
    for name, path, sig in [
        ("errno", os, "pub fn errno("),
        ("is_interrupted", common, "pub fn is_interrupted("),
        ("cleanup", common, "pub unsafe fn cleanup("),
        ("getcwd", os, "pub fn getcwd("),
        ("current_exe", os, "pub fn current_exe("),
        ("fs_exists", "fs/unsupported", "pub fn exists("),
        ("fs_unlink", "fs/unsupported", "pub fn unlink("),
        ("lookup_host", "net/connection/unsupported", "pub fn lookup_host("),
        ("process_output", "process/unsupported", "pub fn output("),
        ("pipe", "pipe/unsupported", "pub fn pipe("),
        ("available_parallelism", thread, "pub fn available_parallelism("),
        ("current_os_id", thread, "pub fn current_os_id("),
        ("yield_now", thread, "pub fn yield_now("),
        ("abort_internal", common, "pub fn abort_internal("),
        ("exit", os, "pub fn exit("),
        ("sleep", thread, "pub fn sleep("),
    ]:
        if not anka or name not in ("abort_internal", "exit"):
            src += export(name, item(path, sig))
    src += "mod host { use std::{ffi::OsString,io::{Error,Result,ErrorKind}};\n"
    src += export("hostname", item("net/hostname/unsupported","pub fn hostname(")) + "}\n"
    src += "impl Instant {\n" + export("instant_now", item("pal/unsupported/time","pub fn now()")) + "}\n"
    for ty, trait, methods in [
        ("Stdin", "Read", ["read"]),
        ("Stdout", "Write", ["write","flush"]),
    ]:
        if anka and ty == "Stdout":
            continue
        src += f"pub struct {ty};\nimpl io::{trait} for {ty} {{\n"
        for method in methods:
            start = io.index(f"fn {method}(", io.index(f"impl io::{trait} for {ty}"))
            src += export(ty.lower()+"_"+method, io[start:io.index("\n    }",start)+6]+"\n")
        src += "}\n"
    return (src.replace("crate::intrinsics", "core::intrinsics")
            .replace("std_io::Error::UNSUPPORTED_PLATFORM", "std_io::Error::from(std_io::ErrorKind::Unsupported)")
            .replace("io::Error::UNSUPPORTED_PLATFORM", "io::Error::from(io::ErrorKind::Unsupported)")
            .replace("Error::UNSUPPORTED_PLATFORM", "Error::from(ErrorKind::Unsupported)")
            .replace("io::Error::UNKNOWN_THREAD_COUNT", "io::Error::from(io::ErrorKind::NotFound)"))


def compile_cases(work, out, src):
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    (work / "oracle.rs").write_text(src + (FILES / "oracle.rs").read_text())
    subprocess.run(["rustc", TOOLCHAIN, "--edition=2024", "oracle.rs"], cwd=work, check=True)
    subprocess.run([work / "oracle"], cwd=work, check=True)
    for name, text in [
        ("original", src),
        ("lost-length", src.replace("Ok(buf.len())", "Ok(0)")),
        ("wrong-error", src.replace("ErrorKind::Unsupported", "ErrorKind::NotFound")),
    ]:
        case = out if name == "original" else work / name
        case.mkdir()
        (case / "fallback.rs").write_text(text)
        result = subprocess.run(["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}",
                                 "--edition=2024", "--crate-type=lib", "-Cpanic=abort",
                                 "-O", "-Zmir-opt-level=4", "-Zinline-mir=yes", "--emit=obj", "-o", work / "host.o", "fallback.rs"],
                                cwd=case, env=dict(os.environ, ANKA_FALLBACK_DIR=str(case)),
                                capture_output=True, text=True)
        emitted = {p.stem for p in case.glob("*.aom")}
        if name == "original":
            if result.returncode or emitted != set(NAMES):
                raise SystemExit(f"Missing unsupported AOMs: {result.stderr}")
        elif result.returncode != 1 or "unreviewed fallback source" not in result.stderr or emitted:
            raise SystemExit(f"Unexpected control result: {name} {result.stderr}")
        print("PASS", name, sorted(emitted) or "rejected", flush=True)


def returns(out, names=NAMES - TERMINAL):
    board = runpy.run_path(str(WRITE["QEMU"] / "qemu/check-standalone.py"))
    board["check_link"]()
    payload = int.from_bytes(WRITE["PAYLOAD"], "little")
    rows = []
    for name in sorted(names):
        folder = out / name
        sized = name in ("stdin_read", "stdout_write")
        size = {"stdin_read": 56, "stdout_write": 64}.get(name, 32)
        for length in ([0, 1, 4, 8] if sized else [0]):
            result = -1 if name in ERRORS else -2 if name == "available_parallelism" else 0
            if name == "stdout_write":
                result = length
            word = result % (1 << 64)
            lines = board["run"](folder / "user.bin", 0, d=payload, payload=length, code_size=size)
            expected = f"EXIT {36 if sized else 12} {size//4-1} {word} 0"
            if lines[-1] != expected or len(lines) != size//4 or any(
                    not s.startswith("STEP ") for s in lines[:-1]):
                raise SystemExit(f"{name} expected {expected}, got {lines}")
            path = f"{name}/n{length}.txt"
            (out / path).write_text("\n".join(lines)+"\n")
            rows.append(f"{path} {size} {payload} {length} {word}\n")
    (out / "returns.tsv").write_text("".join(rows))
    print("PASS QEMU", len(rows), "returns")


def terminals(out, names=TERMINAL):
    exe = WRITE["QEMU"] / "build/standalone/out/qemu-system-anka64"
    if sha(KERNEL) != "c2416c0b411200ac14dc17b88acbdada248d92ad0ae48f66bf19cec37536b0f2":
        raise SystemExit("Review K4P supervisor")
    rows = []
    for name in sorted(names):
        size, a, b = 44, 41, 42
        folder = out / name
        statuses = (101, 101)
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
            irqs = q * 10
            traps = sorted(line for line in lines if line.startswith("TRAP "))
            if traps != [f"TRAP {i} {v} 0 0" for i, v in enumerate(statuses, 1)] or (
                    lines[-1] != f"EXITP {irqs} {statuses[0]} {statuses[1]}"):
                raise SystemExit(f"Bad unsupported terminal outcome: {traps} {lines[-1]}")
            path = f"{name}/q{q}.txt"
            (out / path).write_text(trace)
            rows.append(f"{path} {size} {a} {b} {q} {irqs} {statuses[0]} {statuses[1]}\n")
            print("PASS QEMU", name, lines[-1])
    (out / "terminal.tsv").write_text("".join(rows))
    with (out / "machine.sha256").open("a") as f:
        f.write(f"{sha(KERNEL)}  k4p/kernel.bin\n")


def build(work, archive, out):
    src = source()
    if hashlib.sha256(src.encode()).hexdigest() != "d7d3533fe67ff23423066814e3e1db3a4637fabbb35dcebbe23ad8562ff59099":
        raise SystemExit("Review unsupported PAL or binding drift")
    env = K2["compiler_source"](work, archive)
    K2["prepare"](work)
    probe, cg = work / "probe", work / "cg"
    ref = probe / "src/reference"
    K2["edit"](probe / "src/lib.rs", "mod guest;", "mod guest;\npub use guest::aom::fallback::emit_fallback;")
    with (ref / "aom.rs").open("a") as f:
        for path, module, test in [
            (FILES / "lower.rs", "fallback", False), (FILES / "link.rs", "fallback_link", True),
        ]:
            shutil.copyfile(path, ref / f"{module}.rs")
            if test:
                f.write("\n#[cfg(test)]")
            f.write(f'\n#[path="{module}.rs"] mod {module};\n' if test else
                    f'\n#[path="{module}.rs"] pub mod {module};\n')
    point = 'include!("anka_hook.rs");'
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("fallback_hook.rs");')
    shutil.copyfile(FILES / "hook.rs", cg / "src/fallback_hook.rs")
    (cg / "src/fallback_input.rs").write_text(src)
    print("Building unsupported cg_clif with C03 Wasmtime", flush=True)
    K2["run"](["cargo", TOOLCHAIN, "build", "--offline", "--locked"], cg, env)
    compile_cases(work, out, src)
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "--",
                     "link_fallback", "--nocapture"],
                    probe, dict(os.environ, ANKA_FALLBACK_DIR=str(out)))
    if "1 passed; 0 failed" not in log:
        raise SystemExit("Missing guest linker tests")
    returns(out)
    terminals(out)
    target = work / "machine"
    subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                    ROOT / "mcpur2/Cargo.toml", "--lib", "--target-dir", target], check=True)
    for path in (FILES / "compare.rs", ROOT / "compiler/motor/compare.rs"):
        subprocess.run(["rustc", "--edition=2021", path, "--extern",
                        f"mcpur2={target}/debug/libmcpur2.rlib", "-o", work / "compare"], check=True)
        subprocess.run([work / "compare", out] + (["8"] if path.parent.name == "motor" else []), cwd=ROOT, check=True)
    (out / "SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file()
    ))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "target/unsupported-pal")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        build(stage, args.rustc_dev, stage / "out")
        shutil.copytree(stage / "out", args.out, dirs_exist_ok=True)
        print("Verified artifacts:", args.out)

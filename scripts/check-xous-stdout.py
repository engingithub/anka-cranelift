"""Compile the pinned Xous Write impl and verify its K3 specialization."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/xous"
K2 = runpy.run_path(str(ROOT / "scripts/check-wait.py"))
TOOLCHAIN = K2["TOOLCHAIN"]
QEMU = ROOT.parent / "anka-qemu"
KERNEL = ROOT / "docs/evidence/k3/kernel.bin"
DENIED = 2**64 - 1
PAYLOAD = b"Anka64!\n"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source():
    sysroot = subprocess.check_output(["rustc", TOOLCHAIN, "--print", "sysroot"], text=True)
    std = Path(sysroot.strip()) / "lib/rustlib/src/rust/library/std/src"
    xous = (std / "sys/stdio/xous.rs").read_text()
    log = (std / "os/xous/services/log.rs").read_text()
    body = xous[xous.index("impl io::Write for Stdout"):xous.index("impl Stderr")].strip()
    start = log.index("pub(crate) enum LogLend")
    channel = log[start:log.index("/// Returns a `Connection`", start)]
    binding = """use std::io;
pub struct Stdout;
unsafe extern "Rust" {
    safe fn log_server() -> u32;
    safe fn lend(connection: u32, opcode: usize, data: &[u8], arg1: usize, arg2: usize) -> Result<(usize, usize), u32>;
}
"""
    export = '    #[unsafe(export_name = "stdout_write")]\n    fn write('
    src = binding + channel + body.replace("    fn write(", export) + "\n"
    if hashlib.sha256(src.encode()).hexdigest() != "7aef96916ecbb77c21dedc5f09da692195915799235f08cd3c4c44e45fad6813":
        raise SystemExit("Review changed Xous Write implementation before specializing it")
    return src


def compile_cases(work, out, src):
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    for name, text, error in [
        ("original", src, None),
        ("stderr", src.replace("LogLend::StandardOutput", "LogLend::StandardError"), "unsupported stdout"),
        ("length", src.replace("chunk.len()", "1"), "unsupported stdout"),
        ("copy", src.replace("*dest = *src", "*dest = *src ^ 1"), "unreviewed Xous source"),
    ]:
        case = out if not error else work / name
        case.mkdir(exist_ok=True)
        (case / "xous_stdout.rs").write_text(text)
        p = subprocess.run(["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}", "--edition=2024",
                            "--crate-type=lib", "-Cpanic=abort", "--emit=obj", "-o", work / "host.o",
                            "xous_stdout.rs"], cwd=case, env=dict(os.environ, ANKA_STDOUT_DIR=str(case)),
                           text=True, capture_output=True)
        aom = (case / "stdout_write.aom").is_file()
        if error is None:
            if p.returncode or not aom:
                raise SystemExit(f"Missing stdout AOM: {p.stderr}")
        elif p.returncode != 1 or aom or error not in p.stderr:
            raise SystemExit(f"Unexpected {name} control: {p.stderr}")
        print("PASS", name, error or "emitted", flush=True)


def cases():
    for n in range(9):
        yield f"write{n}", PAYLOAD, 0, n, 0, 0, n
    yield "binary", b"\x00\xff\x80Z\x00x!\n", 0, 8, 0, 0, 8
    yield "slice", PAYLOAD, 2, 4, 0, 0, 4
    yield "uninitialized", PAYLOAD, 7, 2, 0, 0, DENIED
    yield "bounds", PAYLOAD, 15, 2, 0, 0, DENIED
    yield "too-long", PAYLOAD, 0, 9, 0, 0, DENIED
    yield "exact", PAYLOAD, 0, 8, 65528, 0, 8
    yield "quota", PAYLOAD, 0, 8, 65529, 0, DENIED
    for n in range(1, 9):
        yield f"revoke{n}", PAYLOAD, 0, 8, 0, n, DENIED


def run(exe, image, payload, offset, n, used, revoke):
    settings = dict(SUPERVISOR=KERNEL, VECTOR=408, CODE_SIZE=76, ENTRY=0,
                    R0=99, R1=55, R4=n, R5=44, USED=used, REVOKE=revoke, R8=payload, R9=offset)
    desc = [0, 1, 76, 0, 0, image.stat().st_size, 80, 1]
    settings.update({f"BOOT{i}": v for i, v in enumerate(desc)})
    env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
    env.update({"ANKA_" + k: str(v) for k, v in settings.items()})
    return subprocess.check_output([exe, "-M", "anka64-linked", "-cpu", "anka64", "-accel",
                                    "tcg", "-display", "none", "-nodefaults", "-kernel", image],
                                   env=env, text=True, timeout=10)


def replay(out):
    board = runpy.run_path(str(QEMU / "qemu/check-standalone.py"))
    board["check_link"]()
    exe = board["EXE"]
    image = out / "user.bin"
    if sha(KERNEL) != "580a997815a2c95f4ee0b066aa9257c1fe83e9d6431b79439b1f6b9ffe2a4c20":
        raise SystemExit("Review changed K3 supervisor")
    (out / "machine.sha256").write_text(f"{sha(KERNEL)}  kernel.bin\n{sha(exe)}  qemu-system-anka64\n")
    rows = []
    for name, data, off, n, used, revoke, result in cases():
        payload = int.from_bytes(data, "little")
        trace = run(exe, image, payload, off, n, used, revoke)
        lines = trace.splitlines()
        steps = [s.split() for s in lines if s.startswith("STEP ")]
        output = data[off:off+n] if result != DENIED else b""
        expected = ["UART " + output.hex()] if output else []
        expected.append(f"EXIT 32 {len(steps)} {result} {0 if n else 44}")
        other = [s for s in lines if not s.startswith("STEP ")]
        if other != expected or sum(s[2] == "e4000000" for s in steps) != int(n != 0):
            raise SystemExit(f"{name} expected {expected}, got {other}")
        (out / f"{name}.txt").write_text(trace)
        rows.append(f"{name}\t{payload} {off} {n} {used} {revoke} {result}\n")
        print("PASS QEMU", name, *other)
    (out / "cases.tsv").write_text("".join(rows))

    # Replace PADD +0 with MOVI R3,0. Identical cursor bits, lost authority.
    mutant = bytearray(image.read_bytes())
    if mutant[12:16] != (0x9c8a4000).to_bytes(4, "little"):
        raise SystemExit("Review PADD site")
    mutant[12:16] = (0x58c00000).to_bytes(4, "little")
    untagged = out / "untagged.bin"
    untagged.write_bytes(mutant)
    trace = run(exe, untagged, int.from_bytes(PAYLOAD, "little"), 0, 8, 0, 0)
    if "UART" in trace or not trace.rstrip().endswith(f" {DENIED} 0") or "STEP 64 e4000000" not in trace:
        raise SystemExit("Scalar cursor write did not cause a clean denial")
    (out / "untagged.txt").write_text(trace)
    print("PASS QEMU identical cursor bits without tag denied")


def build(work, archive, out):
    src = source()
    env = K2["compiler_source"](work, archive)
    K2["prepare"](work)
    probe = work / "probe"
    cg = work / "cg"
    reference = probe / "src/reference"
    K2["edit"](probe / "src/lib.rs", "mod guest;", "mod guest;\npub use guest::aom::stdout::emit_stdout;")
    with (reference / "aom.rs").open("a") as f:
        f.write('\n#[path="stdout.rs"] pub mod stdout;\n#[cfg(test)] #[path="stdout_link.rs"] mod stdout_link;\n')
    for name in ("stdout.rs", "stdout_link.rs"):
        shutil.copyfile(FILES / name, reference / name)
    point = 'include!("anka_hook.rs");'
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("stdout_hook.rs");')
    shutil.copyfile(FILES / "stdout_hook.rs", cg / "src/stdout_hook.rs")
    (cg / "src/stdout_input.rs").write_text(src)
    print("Building private cg_clif with C03 Wasmtime", flush=True)
    K2["run"](["cargo", TOOLCHAIN, "build", "--offline", "--locked"], cg, env)
    compile_cases(work, out, src)
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "link_xous_stdout",
                     "--", "--nocapture"], probe, dict(os.environ, ANKA_STDOUT_DIR=str(out)))
    if "1 passed; 0 failed" not in log:
        raise SystemExit("Missing guest linker test")
    replay(out)
    target = work / "machine"
    subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                    ROOT / "mcpur2/Cargo.toml", "--lib", "--target-dir", target], check=True)
    subprocess.run(["rustc", "--edition=2021", FILES / "stdout_compare.rs", "--extern",
                    f"mcpur2={target}/debug/libmcpur2.rlib", "-o", work / "compare"], check=True)
    subprocess.run([work / "compare", out], cwd=ROOT, check=True)
    (out / "SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file()
    ))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path, help="matching rustc-dev archive for K2")
    parser.add_argument("--out", type=Path, default=ROOT / "target/xous-stdout")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        build(stage, args.rustc_dev, stage / "out")
        shutil.copytree(stage / "out", args.out, dirs_exist_ok=True)
        print("Verified artifacts:", args.out)

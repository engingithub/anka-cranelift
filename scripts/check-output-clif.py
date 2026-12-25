"""Regenerate the scalar R1 probe using rustc's real Cranelift frontend."""
import argparse
import re
import subprocess
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
src = root.parent / "anka/src/anka64/os/application_run.rs"
evidence = root / "mcpur2/evidence"
rustc = ["rustc", "+nightly-x86_64-apple-darwin"]
rev = "e7d44143a12a526488e4f0c0d7ea8e62a4fe9354"


def extract(pattern):
    result = re.findall(pattern, src.read_text(), re.M | re.S)
    if len(result) != 1:
        raise SystemExit(f"Unexpected source boundary: {pattern}")
    return result[0]


def compile_ir(work, source, symbol, *flags):
    # cg_clif uses rustc's llvm-ir output switch to dump CLIF.
    subprocess.run([*rustc, "-Zcodegen-backend=cranelift", "--crate-type=lib",
                    "-Cpanic=abort", "-O", "--emit=llvm-ir", *flags, source],
                   cwd=work, check=True)
    ir = (work / f"{source.stem}.clif/{symbol}.opt.clif").read_text()
    if symbol == "rust_call" and not re.search(r"fn0 = u0:1 sig0 ; .*::bump\)", ir):
        raise SystemExit("external call binding changed")
    lines = [line.partition(";")[0].rstrip() for line in ir[ir.index("function "):].splitlines()]
    return "\n".join(filter(bool, lines)) + "\n"


interop = root / "mcpur2/examples/interop"


def build():
    parts = ["#![no_std]"]
    for key in ("OUTPUT_BYTES", "IO_CHUNK"):
        parts.append(extract(rf"^pub\(crate\) const {key}\b[^;]*;"))
    function = extract(r"^pub\(crate\) fn output_fits\(.*?^}")
    parts.append(function.replace("pub(crate)", '#[unsafe(no_mangle)] pub extern "C"', 1))
    source = "\n".join(parts) + "\n"
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        source = subprocess.run(["rustfmt", "--edition", "2021", "--emit", "stdout"],
                                input=source, text=True, capture_output=True, check=True).stdout
        (work / "output.rs").write_text(source)
        return {"output.rs": source,
                "output.clif": compile_ir(work, work / "output.rs", "output_fits"),
                "caller.clif": compile_ir(work, interop / "caller.rs", "rust_call")}


def rust_pair(directory):
    # Each build starts from source. Never reuse a previous ROM or CLIF dump.
    directory.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        caller = compile_ir(work, interop / "caller.rs", "rust_call", "--cfg=rust_pair")
        leaf = compile_ir(work, interop / "bump.rs", "bump")
    (directory / "caller.clif").write_text(caller)
    (directory / "bump.clif").write_text(leaf)
    subprocess.run([root / "target/release/examples/link_boot", "--rust-pair", directory],
                   cwd=root, check=True)
    trace = subprocess.check_output([root / "mcpur2/target/release/mcpur2", "--rom",
                                     directory / "rust-pair.rom", "--budget", "20"], text=True)
    (directory / "trace.txt").write_text(trace)
    if (re.findall(r" R0=(\d+) ", trace) != ["41", "42"]
            or re.findall(r" R15=(\d+) ", trace) != ["8176", "8192"]
            or not trace.rstrip().endswith("-> Halted")):
        raise SystemExit(f"Unexpected guest result\n{trace}")
    print("Rust -> Rust on MCPUR2: 41 -> 42, SP restored, halted")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--rust-pair", type=Path, metavar="NEW_DIRECTORY")
    args = parser.parse_args()
    if rev not in subprocess.check_output([*rustc, "-Vv"], text=True):
        raise SystemExit(f"Expected rustc {rev}")
    if args.rust_pair:
        rust_pair(args.rust_pair.resolve())
        raise SystemExit(0)
    for name, text in build().items():
        if args.write:
            (evidence / name).write_text(text)
        elif (evidence / name).read_text() != text:
            raise SystemExit(f"Rust input or CLIF drift in {name}")
        print(name, "OK")

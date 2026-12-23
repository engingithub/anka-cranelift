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


def build():
    if rev not in subprocess.check_output([*rustc, "-Vv"], text=True):
        raise SystemExit(f"Expected rustc {rev}")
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
        # cg_clif uses rustc's llvm-ir output switch to dump CLIF.
        subprocess.run([*rustc, "-Zcodegen-backend=cranelift", "--crate-type=lib",
                        "-Cpanic=abort", "-O", "--emit=llvm-ir", "output.rs"],
                       cwd=work, check=True)
        ir = (work / "output.clif/output_fits.opt.clif").read_text()
        # Strip host CPU flags and diagnostic comments, keep every instruction.
        body = ir[ir.index("function "):]
        lines = [line.partition(";")[0].rstrip() for line in body.splitlines()]
        result = {"output.rs": source, "output.clif": "\n".join(filter(bool, lines)) + "\n"}
        subprocess.run([*rustc, "-Zcodegen-backend=cranelift", "--crate-type=lib",
                        "-Cpanic=abort", "-O", "--emit=llvm-ir", str(root / "mcpur2/examples/interop/caller.rs")],
                       cwd=work, check=True)
        caller = (work / "caller.clif/rust_call.opt.clif").read_text()
        if not re.search(r"fn0 = u0:1 sig0 ; .*::bump\)", caller):
            raise SystemExit("external call binding changed")
        lines = [line.partition(";")[0].rstrip() for line in caller[caller.index("function "):].splitlines()]
        result["caller.clif"] = "\n".join(filter(bool, lines)) + "\n"
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    for name, text in build().items():
        if args.write:
            (evidence / name).write_text(text)
        elif (evidence / name).read_text() != text:
            raise SystemExit(f"Rust input or CLIF drift in {name}")
        print(name, "OK")

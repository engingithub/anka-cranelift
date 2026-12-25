"""Build one Anka64 PAL crate and exercise its native leaves on standalone QEMU."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PAL = ROOT / "compiler/anka64"
BASE = runpy.run_path(str(ROOT / "scripts/check-unsupported-pal.py"))
TERM = runpy.run_path(str(ROOT / "scripts/check-motor-pal.py"))
WRITE = BASE["WRITE"]
K2 = BASE["K2"]
TOOLCHAIN = BASE["TOOLCHAIN"]
sha = BASE["sha"]
SERVICES = {"stdout_write", "exit", "abort_internal"}
PANICS = {"sleep", "instant_now"}
RETURNS = BASE["NAMES"] - SERVICES - PANICS


def prepare(work, archive, src, stubs):
    env = K2["compiler_source"](work, archive)
    K2["prepare"](work)
    probe, cg = work / "probe", work / "cg"
    ref = probe / "src/reference"
    with (ref / "aom.rs").open("a") as mods, (probe / "src/lib.rs").open("a") as exports:
        for module, path, entry in [
            ("abort", "xous/abort.rs", "emit_abort"),
            ("stdout", "xous/stdout.rs", None),
            ("motor", "motor/lower.rs", "emit_motor"),
            ("fallback", "unsupported/lower.rs", "emit_fallback"),
            ("pal", "anka64/lower.rs", "emit_write"),
            ("stdout_link", "xous/stdout_link.rs", None),
            ("motor_link", "motor/link.rs", None),
            ("fallback_link", "unsupported/link.rs", None),
        ]:
            shutil.copyfile(ROOT / "compiler" / path, ref / f"{module}.rs")
            if module.endswith("_link"):
                mods.write("\n#[cfg(test)]")
            mods.write(f'\n#[path="{module}.rs"] pub mod {module};\n')
            if entry:
                exports.write(f"\npub use guest::aom::{module}::{entry};\n")
    point = 'include!("anka_hook.rs");'
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("fallback_hook.rs");\n    include!("pal_hook.rs");')
    for name, folder, text in [("fallback", BASE["FILES"], stubs), ("pal", PAL, src)]:
        shutil.copyfile(folder / "hook.rs", cg / f"src/{name}_hook.rs")
        (cg / f"src/{name}_input.rs").write_text(text)
    print("Building private Anka64 PAL backend", flush=True)
    K2["run"](["cargo", TOOLCHAIN, "build", "--offline", "--locked"], cg, env)


def compile_pal(work, out, src, stubs):
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    for label, text in [
        ("original", src),
        ("discard", src.replace("anka_sys_write(buf)", "Ok(buf.len())")),
        ("constant-status", src.replace("anka_sys_exit(code)", "anka_sys_exit(101)")),
    ]:
        case = out if label == "original" else work / label
        fallback = case / "fallback"
        fallback.mkdir(parents=True)
        (case / "anka_pal.rs").write_text(text)
        (case / "unsupported.rs").write_text(stubs)
        result = subprocess.run(
            ["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}", "--edition=2024",
             "--crate-type=lib", "-Cpanic=abort", "-O", "-Zmir-opt-level=4",
             "-Zinline-mir=yes", "--emit=obj", "-o", work / "host.o", "anka_pal.rs"],
            cwd=case, env=dict(os.environ, ANKA_PAL_DIR=str(case), ANKA_FALLBACK_DIR=str(fallback)),
            capture_output=True, text=True)
        emitted = {p.stem for p in case.glob("*.aom")}
        if label != "original":
            if result.returncode != 1 or "unreviewed Anka PAL source" not in result.stderr or emitted:
                raise SystemExit(f"Unexpected control outcome {label}: {result.stderr}")
            print("PASS rejected", label, flush=True)
            continue
        if result.returncode or emitted != SERVICES | {"stdout_flush"}:
            raise SystemExit(f"Anka PAL emission failed: {emitted} {result.stderr}")
        # The synchronous flush has the same return-only ABI as the no-op stubs.
        for ext in ("aom", "clif"):
            (out / f"stdout_flush.{ext}").rename(fallback / f"stdout_flush.{ext}")
        if {p.stem for p in fallback.glob("*.aom")} != RETURNS | PANICS:
            raise SystemExit("Missing or unexpected fallback AOMs")
        print("PASS 21 Anka64 PAL AOMs", flush=True)


def verify(work, out):
    fallback = out / "fallback"
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "--",
                     "link_fallback", "link_xous_stdout", "link_motor_terminal", "--nocapture"],
                    work / "probe", dict(os.environ, ANKA_PAL_DIR=str(out),
                    ANKA_STDOUT_DIR=str(out), ANKA_MOTOR_DIR=str(out), ANKA_FALLBACK_DIR=str(fallback)))
    if "3 passed; 0 failed" not in log:
        raise SystemExit("Missing PAL linker tests")
    WRITE["replay"](out)
    TERM["terminals"](out, "exit")
    BASE["returns"](fallback, RETURNS)
    BASE["terminals"](fallback, PANICS)
    target = work / "machine"
    subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                    ROOT / "mcpur2/Cargo.toml", "--lib", "--target-dir", target], check=True)
    for path, runs in [
        ("xous/stdout_compare.rs", [(out, [])]),
        ("motor/compare.rs", [(out, ["6"]), (fallback, ["4"])]),
        ("unsupported/compare.rs", [(fallback, ["19"])]),
    ]:
        subprocess.run(["rustc", "--edition=2021", ROOT / "compiler" / path, "--extern",
                        f"mcpur2={target}/debug/libmcpur2.rlib", "-o", work / "compare"], check=True)
        for folder, args in runs:
            subprocess.run([work / "compare", folder, *args], cwd=ROOT, check=True)
    (out / "SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(out)}\n" for p in sorted(out.rglob("*")) if p.is_file()
    ))


def build(work, archive, out):
    src = (PAL / "anka_pal.rs").read_text()
    stubs = BASE["source"](anka=True)
    if hashlib.sha256(stubs.encode()).hexdigest() != "94680e384a79fffd27053d3ce468b1f8fc8d39fc499631859a710d93a6fa4063":
        raise SystemExit("Review unsupported source drift")
    if hashlib.sha256(src.encode()).hexdigest() != "2a2a039e895378caebda7c8b293ddd4fbb36e8a02ac6e2a69ee927ba01b96522":
        raise SystemExit("Review Anka PAL source drift")
    prepare(work, archive, src, stubs)
    compile_pal(work, out, src, stubs)
    verify(work, out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc-dev", type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "target/anka-pal")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        build(stage, args.rustc_dev, stage / "out")
        shutil.copytree(stage / "out", args.out, dirs_exist_ok=True)
        print("Verified artifacts:", args.out)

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
            ("guest_lower", "anka64/guest_lower.rs", "emit_guest"),
            ("guest_link", "anka64/guest_link.rs", None),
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
    K2["edit"](cg / "src/base.rs", point, point + '\n    include!("fallback_hook.rs");\n    include!("pal_hook.rs");\n    include!("guest_hook.rs");')
    for name, folder, text in [("fallback", BASE["FILES"], stubs), ("pal", PAL, src)]:
        shutil.copyfile(folder / "hook.rs", cg / f"src/{name}_hook.rs")
        (cg / f"src/{name}_input.rs").write_text(text)
    shutil.copyfile(PAL / "guest_hook.rs", cg / "src/guest_hook.rs")
    shutil.copyfile(PAL / "guest.rs", cg / "src/guest_input.rs")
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
        artifact = (["--emit=link", "-o", work / "libanka_pal.rlib"] if label == "original"
                    else ["--emit=obj", "-o", work / "host.o"])
        result = subprocess.run(
            ["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}", "--edition=2024",
             "--crate-type=lib", "-Cpanic=abort", "-O", "-Zmir-opt-level=4",
             "-Zinline-mir=yes", *artifact, "anka_pal.rs"],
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


def compile_guest(work, out):
    if sha(PAL / "guest.rs") != "2ff621453fe420d6650404d81001aa9d500f463e9ae56da1bb102a2c9e463e46":
        raise SystemExit("Review guest source drift")
    guest = out / "guest"
    guest.mkdir()
    shutil.copyfile(PAL / "guest.rs", guest / "guest.rs")
    shutil.copyfile(out / "stdout_write.aom", guest / "stdout_write.aom")
    backend = work / "cg/target/debug/librustc_codegen_cranelift.dylib"
    # The rlib supplies Rust types and symbol identities only. Guest ankald
    # consumes the protected AOMs produced by the two in-memory hooks.
    subprocess.run(["rustc", TOOLCHAIN, f"-Zcodegen-backend={backend}", "--edition=2024",
                    "--crate-type=lib", "-Cpanic=abort", "-O", "-Zmir-opt-level=4",
                    "-Zinline-mir=yes", "--emit=obj", "-o", work / "guest.o",
                    "--extern", f"anka_pal={work}/libanka_pal.rlib", "guest.rs"],
                   cwd=guest, env=dict(os.environ, ANKA_GUEST_DIR=str(guest)), check=True)


def replay_guest(out):
    board = runpy.run_path(str(WRITE["QEMU"] / "qemu/check-standalone.py"))
    image = out / "user.bin"
    kernel = out / "kernel.bin"
    k3 = WRITE["KERNEL"].read_bytes()
    rom = kernel.read_bytes()
    if rom[:408] != k3[:408] or rom[408+68:] != k3[408:]:
        raise SystemExit("Unexpected change outside the SYS_EXIT vector prefix")
    desc = [0, 1, 152, 0, 0, image.stat().st_size, 152, 1]
    for name, used, revoke, status in [
        ("success", 0, 0, 0), ("quota", 65529, 0, 1), ("revoked", 0, 4, 1),
    ]:
        opts = dict(SUPERVISOR=kernel, VECTOR=408, R0=99, R1=55, R4=63, R5=44,
                    USED=used, REVOKE=revoke)
        opts.update({f"BOOT{i}": v for i, v in enumerate(desc)})
        lines = board["run"](image, 0, d=0, payload=0, code_size=152,
                             **{"ANKA_" + k: str(v) for k, v in opts.items()})
        (out / f"{name}.txt").write_text("\n".join(lines)+"\n")
        events = [line for line in lines if not line.startswith("STEP ")]
        expected = ["STOP 3"] if status else ["UART 416e6b613634210a", "STOP 3"]
        transfers = [line for line in lines if line.startswith("STEP ") and
                     line.split()[2] in ("e4000000", "e8000000", "f8000000")]
        halt = 0x41d4 if status else 0x41d8
        if events != expected or transfers != [
            "STEP 140 e4000000 16792 2 1", f"STEP {17520 if status else 18052} e8000000 144 2 1",
            "STEP 96 e4000000 16792 1 0", f"STEP {halt} f8000000 {halt} 1 0",
        ] or lines[-2:] != [transfers[-1], "STOP 3"]:
            raise SystemExit(f"Guest {name} failed: {events} {transfers}")
        print("PASS QEMU single guest", name, "SYS_EXIT", status, *events, flush=True)


def verify(work, out):
    fallback = out / "fallback"
    log = K2["run"](["cargo", "test", "--offline", "--locked", "--lib", "--",
                     "link_fallback", "link_xous_stdout", "link_motor_terminal", "link_pal_guest", "--nocapture"],
                    work / "probe", dict(os.environ, ANKA_PAL_DIR=str(out),
                    ANKA_GUEST_DIR=str(out / "guest"), ANKA_K3_KERNEL=str(WRITE["KERNEL"]),
                    ANKA_STDOUT_DIR=str(out), ANKA_MOTOR_DIR=str(out), ANKA_FALLBACK_DIR=str(fallback)))
    if "4 passed; 0 failed" not in log:
        raise SystemExit("Missing PAL linker tests")
    WRITE["replay"](out)
    replay_guest(out / "guest")
    TERM["terminals"](out, "exit")
    BASE["returns"](fallback, RETURNS)
    BASE["terminals"](fallback, PANICS)
    target = work / "machine"
    subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                    ROOT / "mcpur2/Cargo.toml", "--lib", "--target-dir", target], check=True)
    for path, runs in [
        ("anka64/guest_compare.rs", [(out / "guest", [])]),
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
    compile_guest(work, out)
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

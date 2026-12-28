"""Rebuild the three pinned guest libraries independently of Cargo's gimli job.

Run after build-rustc-anka64.sh --guest has staged the debug metadata.
A single CGU gives deterministic object counts for the pinned compiler.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RS = runpy.run_path(str(ROOT / "scripts/check-rs01.py"))
UNPACK = runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["unpack"]
PLATFORM = hashlib.sha256((ROOT / "compiler/rs01/pat1/platform.patch").read_bytes()).hexdigest()
DEPS = ROOT / "target/rustc-anka64/build-pat1" / PLATFORM / "anka64-unknown-none/debug/deps"
CASES = (
    ("memchr", "vendor/memchr-2.7.6", ("core",), (), 203),
    ("miniz_oxide", "vendor/miniz_oxide-0.8.9", ("alloc", "core"), ("adler2", "alloc"), 280),
    ("panic_unwind", "library/panic_unwind", (), ("alloc", "unwind", "libc"), 18),
)


def metadata(dep, features):
    name = "rustc_std_workspace_" + dep if dep == "core" or dep in features else dep
    paths = list(DEPS.glob(f"lib{name}-*.rmeta"))
    # Once std emits metadata, Cargo can also build the compiler's own
    # adler2 and libc. Only the standard-library variants use workspace core.
    if name in ("adler2", "libc"):
        def std_variant(path):
            fingerprint = DEPS.parent / ".fingerprint" / path.stem[3:] / f"lib-{name}.json"
            return fingerprint.is_file() and "rustc-dep-of-std" in json.loads(
                json.loads(fingerprint.read_text())["features"])
        paths = [p for p in paths if std_variant(p)]
    if len(paths) != 1:
        raise SystemExit(f"Expected one guest metadata file for {name} in {DEPS}, found {len(paths)}")
    return f"{dep}={paths[0]}"


def check(backend, work):
    # Cargo pipelines std metadata before the first unrelated AOM failure.
    # Use a normal consumer without the restricted_std feature gate.
    subprocess.run([RS["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={backend}",
                    "--target", ROOT / "compiler/rs01/pat1/anka64-unknown-none.json",
                    "--edition=2024", "--crate-type=lib", "--emit=metadata",
                    f"-Ldependency={DEPS}", "--extern", metadata("std", ()),
                    "--extern", metadata("compiler_builtins", ()),
                    ROOT / "compiler/rs031/std_platform.rs"], cwd=work, check=True)
    print("PASS guest std metadata consumer (System, thread_local!, HashMap)", flush=True)
    for name, source, features, deps, expected in CASES:
        edition = "2021" if features else "2024"
        cmd = [RS["STAGE1"], "-Zunstable-options", "-Zforce-unstable-if-unmarked",
               f"-Zcodegen-backend={backend}", "--target", ROOT / "compiler/rs01/pat1/anka64-unknown-none.json",
               f"--edition={edition}", "--crate-type=rlib", "-Ccodegen-units=1",
               f'--remap-path-prefix={RS["TREE"]}=/rustc/{RS["REV"]}',
               "--emit=link", f"--crate-name={name}", f"-Ldependency={DEPS}"]
        for dep in ("core", "compiler_builtins", *deps):
            cmd.extend(["--extern", metadata(dep, features)])
        if features:
            for feature in ("rustc-dep-of-std", *features):
                cmd.extend(["--cfg", f'feature="{feature}"'])
        subprocess.run([*cmd, RS["TREE"] / source / "src/lib.rs"], cwd=work, check=True,
                       env=dict(os.environ, ANKA_TC144="1", RUSTC_BOOTSTRAP="1"))
        members = UNPACK(work / f"lib{name}.rlib", work)
        if len(members) != expected:
            raise SystemExit(f"{name} expected {expected} AOM objects, found {len(members)}")
        print(f"PASS {name}  {len(members)} AOM objects", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backend", type=Path, default=ROOT / "target/rs03/librustc_codegen_cranelift.dylib")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="anka-rlibs-") as directory:
        check(args.backend.resolve(strict=True), Path(directory))

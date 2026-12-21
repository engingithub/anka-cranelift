"""Run the C03.13 VCode probe against a private copy of the pinned codegen tree."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "scripts" / "c03_2"
WASMTIME = ROOT.parent / "wasmtime"
REVISION = "e3a9996d5c77248abe5a096face4f16cfad1fb8d"
BUILD = ROOT / "target" / "c03.2"


def edit(path, old, new):
    source = path.read_text()
    if source.count(old) != 1:
        raise RuntimeError(f"Check probe integration at {path.name}: {old}")
    path.write_text(source.replace(old, new))


def prepare_anka(stage):
    # The protected linker checks are private to Anka. Add one test entry
    # point in an isolated copy, keeping the actual admission path intact.
    source = ROOT.parent / "anka"
    target = stage / "anka"
    shutil.copytree(source / "src", target / "src")
    shutil.copyfile(source / "Cargo.toml", target / "Cargo.toml")
    for name in ("userspace", "scripts", "theories", "config"):
        (target / name).symlink_to(source / name, target_is_directory=True)
    modules = target / "src/anka64"
    shutil.copyfile(FILES / "ankald_bridge.rs", modules / "ankald_bridge.rs")
    with (modules / "mod.rs").open("a") as out:
        out.write("\npub mod ankald_bridge;\n")


def prepare(stage):
    prepare_anka(stage)
    tree = stage / "wasmtime"
    tree.mkdir()
    archive = stage / "source.tar"
    subprocess.run(["git", "-C", WASMTIME, "archive", "--format=tar",
                    "--output", archive, REVISION], check=True)
    subprocess.run(["tar", "-xf", archive, "-C", tree], check=True)
    subprocess.run(["git", "apply", "--no-index", "-p1", FILES / "codegen.patch"],
                   cwd=tree, check=True)
    for name in ("anka.rs", "protected.rs", "caller.rs"):
        shutil.copyfile(FILES / name, tree / "cranelift/codegen/src/isa/riscv64" / name)

    # Compile the real project modules without adding Cranelift to ordinary builds.
    src = stage / "src"
    shutil.copytree(ROOT / "src", src)
    shutil.copyfile(FILES / "probe.rs", src / "probe.rs")
    for name in ("aom.rs", "sum.rs"):
        shutil.copyfile(FILES / name, src / "guest" / name)
    edit(src / "guest.rs", "pub(super) mod fault;", "pub(super) mod aom;\npub(super) mod fault;")
    shutil.copyfile(src / "operations.rs", tree / "cranelift/codegen/src/isa/riscv64/operations.rs")
    edit(src / "main.rs", "mod operations;", "use cranelift_codegen::isa::riscv64::anka::operations;")
    for name in ("input", "cases", "conflict"):
        edit(src / "sweep.rs", f"\nfn {name}(", f"\npub(super) fn {name}(")
    edit(src / "main.rs", "mod sweep;", "mod sweep;\nmod probe;")
    edit(src / "main.rs", "[] => (),", '[] => return probe::run(false),\n        [flag] if flag == "--aom" => return probe::run(true),\n        [flag] if flag == "--demo" => (),')
    shutil.copyfile(FILES / "Cargo.toml.in", stage / "Cargo.toml")
    shutil.copyfile(FILES / "Cargo.lock", stage / "Cargo.lock")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--aom", action="store_true", help="run the AOM link checks without the exhaustive sweep")
    args = parser.parse_args()
    BUILD.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        stage = Path(tmp)
        prepare(stage)
        print(f"C03.13 using Wasmtime {REVISION}", flush=True)
        command = ["cargo", "run", "--locked", "--target-dir", BUILD / "cargo"]
        if args.aom:
            command.extend(["--", "--aom"])
        subprocess.run(command, cwd=stage, check=True)
        for version, name in (("c03.10", "main.aom"), ("c03.12", "caller.aom"),
                              ("c03.12", "callee.aom"), ("c03.13", "sum.aom"),
                              ("c03.13", "first.aom"), ("c03.13", "second.aom")):
            output = ROOT / "target" / version / name
            output.parent.mkdir(parents=True, exist_ok=True)
            (stage / name).replace(output)
            print(f"Verified module: {output}")

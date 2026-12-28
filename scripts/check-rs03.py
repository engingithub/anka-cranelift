"""Build the pinned alloc consumer, run the linked supervisor, replay on MCPUR2."""
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "compiler/rs03"
BASE = runpy.run_path(str(ROOT / "scripts/check-rs02.py"))
RS = BASE["RS"]
run = BASE["run"]


def check(work):
    RS["verify_core"]()
    version = RS["run"](work, "-Vv")
    if f'commit-hash: {RS["REV"]}' not in version.splitlines():
        raise SystemExit("Run bash scripts/build-rs01.sh first")
    alloc = RS["TREE"] / "library/alloc"
    digest = hashlib.sha256()
    for path in sorted(alloc.rglob("*")):
        if path.is_file():
            digest.update(path.relative_to(alloc).as_posix().encode() + b"\0")
            digest.update(hashlib.sha256(path.read_bytes()).digest())
    if digest.hexdigest() != "b139e205887b2f60d3eab635fa43b64ec119d5ab810ddc718c95eba07a239ee7":
        raise SystemExit("Changed pinned alloc source tree")
    out = work / "out"
    out.mkdir()
    (out / "rustc.txt").write_text(version + "\n")
    plugin = BASE["backend"](work, out)
    BASE["compile_cases"](work, out, plugin)
    runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["build"](work, out, plugin, RS)
    runpy.run_path(str(ROOT / "compiler/fp04/build.py"))["build"](work, out, plugin, RS)
    flags = [RS["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
             "--target", RS["TARGET"], "--edition=2024", "--crate-type=lib",
             "-Ccodegen-units=1", "-O", "--extern", "core=libcore.rmeta",
             "--extern", "compiler_builtins=libcompiler_builtins.rmeta", "-Ldependency=.",
             f'--remap-path-prefix={RS["TREE"]}=/rustc/{RS["REV"]}',
             f"--remap-path-prefix={work}=/rs03"]
    run([*flags, "--crate-name=alloc", "-Zalways-encode-mir", "--emit=metadata",
         alloc / "src/lib.rs"], out)
    # Keep the Box -> Vec calls out of line in the consumer. The
    # pinned alloc metadata above supplies the generic Rust bodies.
    folder = out / "boxvec"
    folder.mkdir()
    archive = folder / "libboxvec.rlib"
    source = ROOT / "compiler/rs031/boxvec.rs"
    run([*flags, "-Copt-level=0", "-Cdebug-assertions=no", "--emit=link",
         "--extern", "alloc=liballoc.rmeta", source, "-o", archive], out,
        dict(os.environ, ANKA_TC144="1"))
    runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["unpack"](archive, folder)
    shutil.copyfile(FILES / "heap.rs", out / "heap.rs")
    obj = [*flags, "-Zmir-opt-level=4", "-Zinline-mir=yes",
           "--extern", "alloc=liballoc.rmeta", "--emit=obj"]
    run([*obj, "heap.rs", "-o", "heap.aom"], out,
        dict(os.environ, ANKA_RS02_CLIF=str(out / "heap.clif")))
    for old, new in [("new::<u64>", "new::<[u64; 2]>"), ("let got = *p;", "let got = value;")]:
        (work / "reject.rs").write_text((out / "heap.rs").read_text().replace(old, new))
        res = subprocess.run([*obj, work / "reject.rs", "-o", "reject.aom"], cwd=out,
                             text=True, capture_output=True)
        if (res.returncode != 1 or "unsupported allocation layout or data flow" not in res.stderr
                or (out / "reject.aom").exists()):
            raise RuntimeError(f"expected rejection of {new}\n{res.stderr}")
    print("PASS unmodified alloc, heap AOM and two negative compiler controls", flush=True)
    ref = work / "probe/src/reference"
    shutil.copyfile(ROOT / "compiler/rs031/scalar_test.rs", ref / "scalar_test.rs")
    BASE["append"](ref / "scalar_test.rs", (ROOT / "compiler/fp07/capture.rs").read_text())
    BASE["append"](ref / "scalar_test.rs", (ROOT / "compiler/fp04/link.rs").read_text())
    # Stage-3's protected application profile is private to dev_compiler.
    # Expose it only inside the temporary test copy of Anka.
    BASE["append"](work / "probe/anka/src/anka64/ankald_bridge.rs",
                   (ROOT / "compiler/rs031/collection_heap.rs").read_text())
    fp06 = ROOT / "compiler/fp06"
    BASE["append"](work / "probe/anka/src/anka64/dev_compiler.rs", (fp06 / "bridge.rs").read_text())
    BASE["append"](ref / "scalar_test.rs", (fp06 / "link.rs").read_text())
    BASE["append"](ref / "aom.rs", '#[cfg(test)] #[path="scalar_test.rs"] mod scalar_test;')
    run(["cargo", "test", "--offline", "--locked", "--lib", "link_rs"], work / "probe",
        dict(os.environ, ANKA_RS02_DIR=str(out), ANKA_RS03_DIR=str(out)))
    count = BASE["execute"](ROOT, out)
    runpy.run_path(str(FILES / "replay.py"))["execute"](ROOT, out)
    machine = work / "machine"
    run(["cargo", "build", "--offline", "--locked", "--lib", "--target-dir", machine],
        ROOT / "mcpur2")
    for folder, args in [(BASE["FILES"], [str(count)]), (FILES, [])]:
        run(["rustc", "--edition=2021", folder / "compare.rs", "--extern",
             f"mcpur2={machine}/debug/libmcpur2.rlib", "-o", work / "compare"], work)
        print(run([work / "compare", out, *args], work).strip())
    hashes = "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(out)}\n"
                     for p in sorted(out.rglob("*")) if p.is_file())
    (out / "SHA256SUMS").write_text(hashes)
    shutil.copytree(out, ROOT / "target/rs03", dirs_exist_ok=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="rs03-") as tmp:
        check(Path(tmp).resolve())

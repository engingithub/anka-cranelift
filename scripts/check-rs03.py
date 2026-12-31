"""Build the pinned alloc consumer, run the linked supervisor, replay on MCPUR2."""
import hashlib
import json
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


def check_at09(work, out, plugin):
    # Keep metadata from the two Rust cfg profiles in separate directories.
    target = ROOT / "compiler/rs01/pat1/anka64-unknown-none.json"
    expected = json.loads(RS["TARGET"].read_text())
    expected.update({"max-atomic-width": 64, "atomic-cas": True})
    if json.loads(target.read_text()) != expected:
        raise SystemExit("PAT1 target drift")
    dest = out / "at09"
    dest.mkdir()
    deps = work / "at09-deps"
    deps.mkdir()
    flags = [RS["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
             "--target", target, "--edition=2024", "--crate-type=rlib", "-Ccodegen-units=1",
             "-O", "-Ldependency=.", f'--remap-path-prefix={RS["TREE"]}=/rustc/{RS["REV"]}']
    cfg = run([*flags, "--print", "cfg"], deps).splitlines()
    widths = {line for line in cfg if line.startswith("target_has_atomic=")}
    if widths != {f'target_has_atomic="{n}"' for n in (8, 16, 32, 64, "ptr")}:
        raise SystemExit(f"Unexpected PAT1 widths {widths}")
    library = RS["TREE"] / "library"
    env = dict(os.environ, ANKA_TC144="1", RUSTC_BOOTSTRAP="1")
    for name in ("core", "compiler_builtins", "alloc"):
        path = library / name
        opts = []
        if name == "compiler_builtins":
            path = library / "compiler-builtins/compiler-builtins"
            opts = ["--cfg", 'feature="compiler-builtins"', "--cfg", 'feature="mem"',
                    "--cfg", "f128_enabled", "--cfg", "f16_enabled"]
        run([*flags, "-Zno-codegen", "--emit=metadata,link", "--crate-name", name,
             *opts, path / "src/lib.rs"], deps, env)
        flags.extend(["--extern", f"{name}=lib{name}.rmeta"])
    # Exercise the same host/target split as the guest Cargo wrapper.
    # Successful expansion is stronger than comparing the two commit hashes.
    (deps / "host_macro.rs").write_text(
        "extern crate proc_macro;\n"
        "#[proc_macro] pub fn answer(_: proc_macro::TokenStream) -> proc_macro::TokenStream {\n"
        '    "42u8".parse().unwrap()\n}\n')
    run([RS["BUILD"] / "host/bin/rustc", "--edition=2024", "--crate-type=proc-macro",
         "host_macro.rs", "-o", "libhost_macro.dylib"], deps)
    (deps / "macro_user.rs").write_text(
        "#![no_std]\nconst _: () = assert!(host_macro::answer!() == 42);\n")
    run([*flags, "--extern", "host_macro=libhost_macro.dylib", "--emit=metadata",
         "macro_user.rs"], deps, env)
    print("PASS Darwin host macro expansion on PAT1", flush=True)
    unpack = runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["unpack"]
    for case, folder, options in (
            ("pat", dest, []),
            ("life", out / "atlife", ["-Zinline-mir=no"]),
            ("tcase", out / "tcase", ["-Zinline-mir=no"]),
            ("parts", out / "parts", ["-Zinline-mir=no"]),
            ("variant", out / "variant", ["-Copt-level=0", "-Zinline-mir=no"]),
            ("ownerlane", out / "ownerlane", ["-Copt-level=0", "-Zinline-mir=no"]),
            ("sharedmap", out / "sharedmap", ["-Copt-level=0", "-Zinline-mir=no"]),
            ("recordargs", out / "recordargs", ["-Copt-level=0", "-Zinline-mir=no"]),
            ("forwarding", out / "forwarding", ["-Copt-level=0", "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no"]),
            ("guarded_read", out / "guarded_read", ["-Copt-level=0", "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no"]),
            ("local_capture", out / "local_capture", ["-Copt-level=0", "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no"]),
            ("displace", out / "displace", ["-Copt-level=0", "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no"]),
            ("tagpair", out / "tagpair", ["-Copt-level=0", "-Zinline-mir=no"]),
            ("nodevec", out / "nodevec", ["-Zinline-mir=no"])):
        folder.mkdir(exist_ok=True)
        archive = folder / f"lib{case}.rlib"
        run([*flags, *options, "--emit=link", ROOT / f"compiler/rs031/{case}.rs",
             "-o", archive], deps, env)
        unpack(archive, folder)
    # Compile the patched System methods independently of unrelated std
    # monomorphizations. Only the fixture gives them stable link names.
    platform = deps / "platform"
    for rel in ("std/build.rs", "std/src/sys/alloc/mod.rs",
                "std/src/sys/thread_local/mod.rs", "std/src/sys/random/mod.rs"):
        (platform / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(library / rel, platform / rel)
    patch = ROOT / "compiler/rs01/pat1/platform.patch"
    subprocess.run(["patch", "-s", "-F", "0", "-p1"], cwd=platform,
                   input=patch.read_bytes(), check=True)
    methods = (platform / "std/src/sys/alloc/anka.rs").read_text()
    (deps / "system.rs").write_text(methods.replace(
        "    unsafe fn ", "    #[unsafe(no_mangle)]\n    unsafe fn "))
    folder = out / "atsystem"
    folder.mkdir(exist_ok=True)
    archive = folder / "libstd.rlib"
    shutil.copyfile(ROOT / "compiler/rs031/system.rs", deps / "std.rs")
    run([*flags, "--emit=link", "std.rs", "-o", archive], deps, env)
    unpack(archive, folder)
    # Exercise the public ordering dispatchers out of line as well.
    run([*flags, "-Copt-level=0", "-Zinline-mir=no", "--emit=link",
         ROOT / "compiler/rs031/atomic_api.rs"], deps, env)
    print("PASS PAT1 target cfg, Rust atomic API, Arc and Weak archives", flush=True)


def check_local_key(deps, out, plugin):
    # The survey's failed std build still emits metadata. Use only its
    # private PAT1 directory, never a previous guest build or host sysroot.
    dest = out / "local_key"
    dest.mkdir()
    args = [RS["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
            "--target", ROOT / "compiler/rs01/pat1/anka64-unknown-none.json",
            "--edition=2024", "--crate-type=lib", "-Ccodegen-units=1",
            "-Cdebug-assertions=no", "-Coverflow-checks=no", "-Zinline-mir=no",
            f"-Ldependency={deps}", "--emit=link", ROOT / "compiler/rs031/local_key.rs"]
    for name in ("core", "compiler_builtins", "std"):
        meta, = deps.glob(f"lib{name}-*.rmeta")
        args.extend(["--extern", f"{name}={meta}"])
    env = dict(os.environ, ANKA_TC144="1")
    archive = dest / "liblocal_key.rlib"
    run([*args, "-o", archive], dest, env)
    runpy.run_path(str(ROOT / "compiler/rs031/test.py"))["unpack"](archive, dest)
    bad = dest / "invalid.rlib"
    failed = subprocess.run([*args, "--cfg", "lookalike", "-o", bad], cwd=dest,
                            env=env, capture_output=True, text=True)
    if (failed.returncode != 1 or bad.exists()
            or "expected direct borrow call in local_key::Fake::try_with" not in failed.stderr):
        raise RuntimeError(f"expected lookalike rejection\n{failed.stderr}")
    print("PASS local_key rejection for lookalike", flush=True)


def stage_link_tests(work):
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


def check(work, std_deps):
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
    check_local_key(std_deps, out, plugin)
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
    check_at09(work, out, plugin)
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
    stage_link_tests(work)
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
    parent = ROOT / "target/abi-survey"
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="run.", dir=parent))
    print(f"Survey directory  {out}", flush=True)
    with tempfile.TemporaryDirectory(prefix="anka-survey-") as temp:
        work = Path(temp).resolve()
        survey = runpy.run_path(str(ROOT / "scripts/survey-rustc-anka64.py"))["survey"]
        survey(work, out, False, std=True)
        with tempfile.TemporaryDirectory(prefix="rs03-") as tmp:
            check(Path(tmp).resolve(), work / "std-cargo/target/anka64-unknown-none/debug/deps")

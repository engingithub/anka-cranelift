"""Rebuild K3 from local Anka sources and check the recorded linked bytes."""
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "kernel/k3"
EVIDENCE = ROOT / "docs/evidence/k3"
BUILD = ROOT / "target/k3"
PIN = runpy.run_path(str(ROOT / "scripts/audit-native-kernel.py"))
rustc = ["rustc", PIN["TOOLCHAIN"]]
if PIN["REV"] not in subprocess.check_output([*rustc, "-Vv"], text=True):
    raise SystemExit("wrong rustc for K3")
BUILD.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
    work = Path(tmp)
    probe = work / "probe"
    probe.mkdir()
    runpy.run_path(str(ROOT / "scripts/check-c03.py"))["prepare"](probe)
    src = probe / "src/reference"
    anka = probe / "anka"
    for name, digest in [
        ("os.rs", "0e77a6d45b738581cf9d6619996571c4c3a5afb7200086cf4da100f5849ddad4"),
        ("os/application_run.rs", "3a915005a2bbc5d5feaa0736b1dd7fae2df5e704245b910ef3654b7a8c70c291"),
    ]:
        if hashlib.sha256((anka / "src/anka64" / name).read_bytes()).hexdigest() != digest:
            raise SystemExit(f"Review K3 source projection after change in {name}")
    out = work / "out"
    out.mkdir()
    source = runpy.run_path(str(FILES / "project.py"))["project"](anka)
    (out / "guest.rs").write_text(source)
    subprocess.run(["rustfmt", "--edition", "2021", "guest.rs"], cwd=out, check=True)
    subprocess.run([*rustc, "-Zcodegen-backend=cranelift", "-Cpanic=abort", "--crate-type",
                    "lib", "-O", "--emit=llvm-ir", "--edition", "2021", "guest.rs"], cwd=out, check=True)
    lower = runpy.run_path(str(FILES / "lower.py"))["lower"]
    for name in ("startup", "vector"):
        raw = (out / f"guest.clif/{name}.opt.clif").read_text()
        body = raw[raw.index("function "):]
        lines = [s.partition(";")[0].rstrip() for s in body.splitlines()]
        ir = "\n".join(filter(bool, lines)) + "\n"
        (out / f"{name}.clif").write_text(ir)
        (src / f"{name}.inc").write_text(lower(ir, name == "startup"))
    # Reuse the scalar module writer and the private protected linker tests.
    builder = (ROOT / "examples/link_boot.rs").read_text()
    i = builder.index("fn object(")
    (src / "scalar.inc").write_text(builder[i:builder.index("\n}", i)+2])
    for name in ("k3.rs", "cases.txt"):
        shutil.copyfile(FILES / name, src / name)
    shutil.copyfile(FILES / "cases.txt", out / "cases.txt")
    with (src / "aom.rs").open("a") as f:
        f.write('\n#[cfg(test)] #[path="k3.rs"] mod k3;\n')
    with (anka / "src/anka64/os.rs").open("a") as f:
        f.write("\n" + (FILES / "reference.rs").read_text())
    log = subprocess.run(["cargo", "test", "--offline", "--locked", "--target-dir",
                          ROOT / "target/c03.2/cargo", "--bin", "anka-vcode-probe",
                          "k3_reference", "--", "--nocapture"],
                         cwd=probe, env=dict(os.environ, K3_OUT=str(out)),
                         text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(log.stdout[-1400:])
    if log.returncode or "1 passed; 0 failed" not in log.stdout:
        raise SystemExit("reference execution failed")
    expected = {"guest.rs", "startup.clif", "vector.clif", "cases.txt", "guest.asm",
                "reference.tsv", "init.bin", "kernel.bin", "startup.aom", "vector.aom",
                "main.aom", "invoke.aom"}
    if {path.name for path in EVIDENCE.iterdir()} != expected:
        raise SystemExit("Incomplete or unexpected K3 evidence")
    for path in EVIDENCE.iterdir():
        if path.read_bytes() != (out / path.name).read_bytes():
            raise SystemExit(f"K3 drift in {path.name}")
    print("PASS: all K3 sources, modules, linked images and MCPUR traces reproduced")

"""Rebuild K4B from local Anka sources and check the recorded linked bytes."""
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ROOT / "kernel/k4b"
EVIDENCE = ROOT / "docs/evidence/k4b"
BUILD = ROOT / "target/k4b"
PIN = runpy.run_path(str(ROOT / "scripts/audit-native-kernel.py"))
rustc = ["rustc", PIN["TOOLCHAIN"]]
if PIN["REV"] not in subprocess.check_output([*rustc, "-Vv"], text=True):
    raise SystemExit("wrong rustc for K4B")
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
        ("os/native_events.rs","b86da1d0017c2253e966db693bd94dd3c57c52261b43ea46909e414f2b25fde9"),
        ("os/native_events/syscall.rs","03c0ebc1a7690e6ac827c0e95283c23fb6f7309463e40489f34e4575ee3551bd"),
        ("os/application_run.rs", "3a915005a2bbc5d5feaa0736b1dd7fae2df5e704245b910ef3654b7a8c70c291"),
    ]:
        if hashlib.sha256((anka / "src/anka64" / name).read_bytes()).hexdigest() != digest:
            raise SystemExit(f"Review K4B source projection after change in {name}")
    out = work / "out"
    out.mkdir()
    source = runpy.run_path(str(FILES / "project.py"))["project"](anka)
    (out / "guest.rs").write_text(source)
    subprocess.run(["rustfmt", "--edition", "2021", "guest.rs"], cwd=out, check=True)
    subprocess.run([*rustc, "-Zcodegen-backend=cranelift", "-Cpanic=abort", "--crate-type",
                    "lib", "-O", "--emit=llvm-ir", "--edition", "2021", "guest.rs"], cwd=out, check=True)
    lower = runpy.run_path(str(ROOT / "kernel/k3/lower.py"))["lower"]
    for name in ("kernel",):
        raw = (out / f"guest.clif/{name}.opt.clif").read_text()
        body = raw[raw.index("function "):]
        lines = [s.partition(";")[0].rstrip() for s in body.splitlines()]
        ir = "\n".join(filter(bool, lines)) + "\n"
        (out / f"{name}.clif").write_text(ir)
        (src / f"{name}.inc").write_text(lower(ir, False, processes=True, events=True))
    # Reuse the scalar module writer and the private guest linker probe.
    builder = (ROOT / "examples/link_boot.rs").read_text()
    i = builder.index("fn object(")
    (src / "scalar.inc").write_text(builder[i:builder.index("\n}", i)+2])
    shutil.copyfile(FILES / "k4b.rs", src / "k4b.rs")
    with (src / "aom.rs").open("a") as f:
        f.write('\n#[cfg(test)] #[path="k4b.rs"] mod k4b;\n')
    with (anka / "src/anka64/os.rs").open("a") as f:
        f.write("\n" + (FILES / "oracle.rs").read_text())
    log = subprocess.run(["cargo", "test", "--offline", "--locked", "--target-dir",
                          ROOT / "target/c03.2/cargo", "--bin", "anka-vcode-probe",
                          "k4b_reference", "--", "--nocapture"],
                         cwd=probe, env=dict(os.environ, K4B_OUT=str(out)),
                         text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(log.stdout[-1400:])
    if log.returncode or "1 passed; 0 failed" not in log.stdout:
        raise SystemExit("reference execution failed")
    expected = {"guest.rs","kernel.clif","kernel.aom","kernel.bin","main.aom",
                "invoke.aom","user.bin","user.asm","reference.tsv","layout.txt"}
    if {path.name for path in EVIDENCE.iterdir()} != expected:
        raise SystemExit("Incomplete or unexpected K4B evidence")
    for path in EVIDENCE.iterdir():
        if path.read_bytes() != (out / path.name).read_bytes():
            raise SystemExit(f"K4B drift in {path.name}")
    print("PASS: all K4B sources, modules, linked images and MCPUR traces reproduced")

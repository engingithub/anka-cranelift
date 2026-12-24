"""Reproduce the hosted launch witness without writing to the Anka tree."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "verification/reference"))

from k4l.instrument import instrument
from k4l.verify import CASES, verify

ROOT = Path(__file__).resolve().parents[1]
ANKA = ROOT.parent / "anka"
EXPECTED = ROOT / "docs/evidence/k4l"


def capture(work, out):
    for name in ("src", "config", "examples", "theories", "userspace", "scripts"):
        shutil.copytree(ANKA/name, work/name)
    for name in ("Cargo.toml", "Cargo.lock", "LICENSE"):
        shutil.copyfile(ANKA/name, work/name)
    src = work / "src/anka64"
    files = ("os.rs", "core.rs", "dev_runner.rs", "dev_shell.rs", "fabric.rs",
             "os/application_entry.rs", "ankald.rs", "pointer_frames.rs")
    with (out / "upstream.sha256").open("w") as manifest:
        for name in files:
            digest = hashlib.sha256((src/name).read_bytes()).hexdigest()
            print(f"{digest}  src/anka64/{name}", file=manifest)
    instrument(src)
    env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
    env.update(K4L_OUT=str(out), CARGO_TARGET_DIR=str(work/"target"))
    result = subprocess.run(
        ["cargo", "test", "--locked", "--offline", "--lib", "--",
         "anka64::os::application_entry::tc123_tests::k4l_capture", "--exact"],
        cwd=work, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if result.returncode or "1 passed; 0 failed" not in result.stdout:
        print(result.stdout)
        raise SystemExit("K4L.1 capture failed")
    verify(out)


def main():
    with tempfile.TemporaryDirectory(prefix="k4l-") as tmp:
        work = Path(tmp)
        out = work / "evidence"
        out.mkdir()
        capture(work, out)
        files = {p.name for p in out.iterdir()} | {p.name for p in EXPECTED.iterdir()}
        for name in sorted(files):
            if not all((d/name).is_file() for d in (out, EXPECTED)) or (
                    (out/name).read_bytes() != (EXPECTED/name).read_bytes()):
                raise SystemExit(f"Review K4L.1 drift in {name}")
        print(f"PASS K4L.1: {len(CASES)} hosted launch cases, {len(files)} files reproduced")


if __name__ == "__main__":
    main()

"""Run an external CPU/Fabric consumer and Anka tests without editing Anka."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ANKA = ROOT.parent / "anka"
FILTERS = ("p107_event_", "p107_frame_", "p107_interleaved_", "p107_encoded_frames",
           "anka64::placement::", "anka64::fabric::tests::", "anka64::core::tests::addressing::")


def main():
    image = (ROOT / "docs/evidence/k4p/user.bin").read_bytes()
    if hashlib.sha256(image).hexdigest() != "30db2d5caaaf87fb5a608e7ca7a700f9f61708761af383b488a5045074dd85ab":
        raise SystemExit("Unexpected K4P image")
    with tempfile.TemporaryDirectory(prefix="reuse-") as tmp:
        work = Path(tmp)
        for name in ("src", "config", "examples", "theories", "userspace", "scripts"):
            shutil.copytree(ANKA / name, work / name)
        for name in ("Cargo.toml", "Cargo.lock", "LICENSE"):
            shutil.copyfile(ANKA / name, work / name)
        digest = hashlib.sha256()
        for path in sorted((work / "src").rglob("*.rs")):
            digest.update(path.relative_to(work).as_posix().encode() + b"\0")
            digest.update(hashlib.sha256(path.read_bytes()).digest())
        print("Anka src Rust digest", digest.hexdigest(), flush=True)
        (work / "user.bin").write_bytes(image)
        shutil.copyfile(ROOT / "verification/reference/mcpur2_reuse.rs",
                        work / "examples/mcpur2_reuse.rs")
        env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
        env["CARGO_TARGET_DIR"] = str(work / "target")
        common = ["--offline", "--locked", "--features", "qemu-frames"]
        subprocess.run(["cargo", "run", *common, "--example", "mcpur2_reuse"],
                       cwd=work, env=env, check=True)
        tests = subprocess.run(["cargo", "test", *common, "--lib", "--", *FILTERS],
                               cwd=work, env=env, stdout=subprocess.PIPE, text=True)
        print(tests.stdout)
        tests.check_returncode()
        for prefix in FILTERS:
            if not any(prefix in line and line.endswith(" ... ok") for line in tests.stdout.splitlines()):
                raise SystemExit(f"No passing test for {prefix}")


if __name__ == "__main__":
    main()

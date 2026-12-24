"""Check a private miniature with the same Rust method and mutated inputs."""
import os
import subprocess


def check(work, toolchain, backend, original):
    start = original.index("pub fn is_schedulable(&self)")
    body = original[start:original.index("\n    }", start)+6]
    prelude = """#![no_std]
pub mod anka64 { pub mod os {
#[derive(PartialEq)]
pub enum ProcessState { Running, Zombie, Free, Retired }
pub struct Process {
    state:ProcessState, waiting_on:Option<u64>, io_wait:Option<u64>,
    recv_wait:Option<u64>, event_wait:Option<u64>, heap_free_wait:Option<u64>,
    native_paused:bool, native_wait:Option<u64>,
}
impl Process {
#[unsafe(no_mangle)]
"""
    for name, changed, reason in [
        ("matching", body, None),
        ("state", body.replace("::Running", "::Zombie"), "unsupported state test"),
        ("query", body.replace("io_wait.is_none", "io_wait.is_some"), "unsupported wait query"),
        ("pause", body.replace("!self.native_paused", "self.native_paused"), "unsupported scheduler"),
        ("duplicate", body.replace("self.io_wait", "self.recv_wait"), "unsupported scheduler"),
    ]:
        stage = work / ("schedule-" + name)
        stage.mkdir()
        (stage / "anka.rs").write_text(prelude + changed + "\n}}}\n")
        r = subprocess.run(["rustc", toolchain, backend, "--edition", "2024",
                            "--crate-type", "lib", "-Cpanic=abort", "--emit=obj", "anka.rs"],
                           cwd=stage, env=dict(os.environ, ANKA_SCHEDULE_DIR=str(stage)),
                           capture_output=True, text=True)
        result = stage / "is_schedulable.aom"
        if reason:
            if r.returncode == 0 or reason not in r.stderr or result.exists():
                raise RuntimeError(f"failed rejection control {name}: {r.stderr}")
        elif r.returncode or result.read_bytes() != (work / "out" / result.name).read_bytes():
            raise RuntimeError(f"layout-independent emission failed: {r.stderr}")
    print("PASS: scheduler layout change, state, wait query, pause polarity and duplicate field controls")

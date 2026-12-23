"""MCPUR2.02 and MCPUR2.04. Build the standalone CPU from a clean source-only tree."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent


def run(folder, *args, expect=0):
    result = subprocess.run(args, cwd=folder, capture_output=True, text=True, timeout=90,
                            env=dict(os.environ, CARGO_TARGET_DIR=str(folder / "target"),
                                     CARGO_HOME=str(folder.parent / "cargo-home")))
    if result.returncode != expect:
        raise SystemExit(f"unexpected status {result.returncode} for {args}\n"
                         f"{result.stdout}{result.stderr}")
    return result.stdout


def main():
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "mcpur2"
        project.mkdir()
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy(ROOT / name, project)
        for name in ("src", "tests"):
            shutil.copytree(ROOT / name, project / name)
        (project / "evidence").mkdir()
        smoke = ROOT / "evidence/cpu-smoke.txt"
        shutil.copy(smoke, project / "evidence")
        run(project, "cargo", "build", "--locked", "--offline", "--release")
        exe = str(project / "target/release/mcpur2")
        trace = run(project, exe)
        if trace != smoke.read_text():
            raise SystemExit(f"smoke trace changed\n{trace}")
        print(trace, end="")
        reset = run(project, exe, "--supervisor")
        if reset != (ROOT / "evidence/supervisor-reset.txt").read_text():
            raise SystemExit(f"reset trace changed\n{reset}")
        partial = project / "partial.bin"
        partial.write_bytes(b"abc")
        if run(project, exe, "--supervisor", str(partial), expect=2):
            raise SystemExit("invalid boot image produced guest output")
        run(project, "cargo", "test", "--locked", "--offline", "--lib", "boot::tests")
        boot = project / "src/boot.rs"
        original = boot.read_text()
        controls = [
            ("interrupts_enabled: false", "interrupts_enabled: true", "cold_reset_and_first_fetch"),
            ("stack.origin = STACK_BASE as usize", "stack.origin = 4096", "stack_and_text_are_independent"),
            ("if !fits(d.trap_pc)", "if false", "reject_descriptor_substitution"),
            ("d.stack != trusted.stack", "false", "reject_descriptor_substitution"),
            ("STACK_BASE + 8..=", "STACK_BASE..=", "reject_descriptor_substitution"),
            ("bank.slot.is_some()", "false", "reject_unavailable_resources"),
        ]
        for old, new, test in controls:
            if original.count(old) != 1:
                raise SystemExit(f"boot mutation target changed: {old}")
            boot.write_text(original.replace(old, new))
            name = "boot::tests::" + test
            out = run(project, "cargo", "test", "--locked", "--offline", "--lib", name, expect=101)
            if f"test {name} ... FAILED" not in out:
                raise SystemExit(f"boot mutation escaped {test}: {old}")
        boot.write_text(original)
        print(f"{len(controls)} boot mutations detected")
        # Hand-coded, independent of the embedded fixture. Use a different
        # source register and negative immediate to rule out a canned result.
        for words, status, marker in [
            ([0x58400064, 0x4007fff9, 0xf8000000], 0, "Halted steps=3 PC=8 R0=93"),
            ([0x58000007], 1, "FetchFault(Range) steps=1 PC=4 R0=7"),
            ([0], 1, "UnsupportedInstruction(0) steps=0 PC=0"),
            ([], 2, ""),
            ([0] * 1025, 2, ""),
        ]:
            path = project / "fixture.bin"
            path.write_bytes(b"".join(word.to_bytes(4, "little") for word in words))
            output = run(project, exe, str(path), expect=status)
            if marker not in output:
                raise SystemExit(f"image replay mismatch: {output}")
        print("5 file inputs checked in isolated release build")
        tests = ("cargo", "test", "--locked", "--offline", "--test", "cpu")
        run(project, *tests)
        cpu = project / "src/cpu.rs"
        source = cpu.read_text()
        faults = [
            ("Access::Fetch", "Access::Read", "fetch_faults_are_precise"),
            ("u32::from_le_bytes", "u32::from_be_bytes", "smoke_runs_through_fabric_once"),
            ("((word << 14) as i32)", "((word << 14) as u32)", "immediate_limits_and_distinct_registers"),
            ("self.halted = true;", "self.pc += 4; self.halted = true;", "smoke_runs_through_fabric_once"),
            ("steps.len() == budget", "steps.len() > budget", "budget_never_fetches_the_next_word"),
            ("c: carry", "c: false", "arithmetic_flags_survive_movi_and_halt"),
        ]
        for old, new, test in faults:
            if source.count(old) != 1:
                raise SystemExit(f"mutation target changed: {old}")
            cpu.write_text(source.replace(old, new))
            output = run(project, *tests, test, expect=101)
            if f"test {test} ... FAILED" not in output:
                raise SystemExit(f"mutation escaped {test}: {old}")
        print(f"{len(faults)} CPU mutations detected")


if __name__ == "__main__":
    main()

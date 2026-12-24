"""Trace bootstrap boundaries in a disposable copy of the current Anka files."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BASE = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
TEST = """
    #[test]
    fn hi01_descriptor_success_is_distinct_from_protected_admission() {
        let mut fabric = Fabric::new(0x100000);
        let obj = fabric.alloc_object("init", 0x1000, ObjectKind::Memory);
        assert!(fabric.place_object(obj, 0));
        // PFRAME requires a manifest. The image is sealed, but has none.
        let mut asm = Asm64::new();
        asm.pframe(0);
        asm.halt();
        let bytes = asm.to_bytes();
        assert!(fabric.initialize_object(obj, 0, &bytes));
        assert!(fabric.seal_object(obj));
        let mut kernel = Kernel::new(fabric);
        let info = valid_boot_info(obj, bytes.len() as u64);
        kernel.boot(&info).unwrap();
        assert_eq!(kernel.processes.len(), 1);
        assert!(matches!(kernel.processes[0].result, Some(ProcessResult::ProtectionFault)));
        assert!(matches!(kernel.boot(&info), Err(BootError::AlreadyBooted)));
        kernel.run(10, 2);
        assert!(matches!(kernel.processes[0].result, Some(ProcessResult::ProtectionFault)));
    }
"""
FILTERS = ["hi01_descriptor_", "p80_boot_return_42", "p80e_", "p86_system_image_boot",
           "p93e3_", "p93e4a_", "p93e4b_"]


def run(probes, filters, *, dispatch=False, edits=()):
    source = BASE["ANKA"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "RUST", "CARGO_", "PYTHON"))}
    with tempfile.TemporaryDirectory(prefix="hi01-initial-") as tmp:
        work = Path(tmp)
        for name in BASE["TREES"]:
            shutil.copytree(source / name, work / name)
        for name in BASE["FILES"]:
            (work / name).parent.mkdir(exist_ok=True)
            shutil.copyfile(source / name, work / name)
        pins = BASE["pin"](work)
        if pins != BASE["pin"](source):
            raise SystemExit("Anka inputs changed while staging")
        for module, anchor, replacement in edits:
            path = work / "src/anka64" / (module + ".rs")
            raw = path.read_text()
            if raw.count(anchor) != 1:
                raise SystemExit("Review observation point in " + module)
            path.write_text(raw.replace(anchor, replacement))
        for module, function, test in probes:
            tests = work / "src/anka64" / (module + ".rs")
            anchor = "    #[test]\n    fn " + function + "()"
            raw = tests.read_text()
            if raw.count(anchor) != 1:
                raise SystemExit("Review test placement in " + module)
            tests.write_text(raw.replace(anchor, test + anchor))
        env["CARGO_TARGET_DIR"] = str(work / "target")
        cmd = ["cargo", "test", "--release", "--offline", "--locked", "--lib",
               "--", "--test-threads=1", *filters]
        if dispatch:
            cmd[cmd.index("--"):cmd.index("--")] = ["--features", "qemu-kernel"]
        proc = subprocess.run(cmd, cwd=work, env=env, stdout=subprocess.PIPE, text=True)
        if proc.returncode:
            raise SystemExit(proc.stdout or f"cargo test exited with {proc.returncode}")
        out = proc.stdout
        passed = sorted(line.split()[1] for line in out.splitlines()
                        if line.startswith("test ") and line.endswith(" ... ok"))
        missing = [f for f in filters if not any(
            f in name if "::" in f else name.split("::")[-1].startswith(f) for name in passed)]
        if missing:
            raise SystemExit(f"Missing test families: {missing}")
        report = dict(inputs=pins, passed=passed)
        if dispatch or edits:
            report["command"] = cmd
            report["rustc"] = subprocess.check_output(["rustc", "-Vv"], env=env, cwd=work, text=True)
        print(json.dumps(report, sort_keys=True, indent=2))


if __name__ == "__main__":
    run([("bootstrap_tests", "p80e_image_not_sealed", TEST)], FILTERS)

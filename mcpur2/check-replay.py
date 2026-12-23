"""FM16.01–02. Build without Anka, replay the archive and require specific failing tests."""
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
FAULTS = [
    ("self.gate != Gate::Open || self.pins[slot].is_some()", "self.pins[slot].is_some()", "closure_races"),
    ("if self.pins.iter().any(Option::is_some)", "if self.pins[0].is_some()", "closure_races"),
    ("p.posted = Some(data.to_vec());", "self.pins[t.port as usize] = None;", "closure_races"),
    ("self.images[p.side].store(p.span.clone(), data);\n        self.pins[slot]",
     "self.pins[slot]", "closure_races"),
    ("if acks != [true, true]", "if !acks[0]", "closure_races"),
    ("let slot = endpoint as usize;", "let slot = t.port as usize;", "identity_includes_endpoint_and_ticket"),
    ("if *current != id", "if false", "old_receipt_cannot_clear_next_attempt"),
    ("return Decision::Deferred;", "// publish while busy", "replay_all_schedules"),
    ("self.epoch += 1;", "// drop version change", "replay_all_schedules"),
    ("self.side = 1 - old;", "self.side = 1 - old; self.images[self.side].tags.fill(false);",
     "replay_all_schedules"),
    ("self.images[old] = Image::clean(self.images[old].data.len());",
     "// omit scrub", "replay_all_schedules"),
    ("self.stage != Stage::Granted", "false", "revoke_before_device_prepare_emits_no_frame"),
]


def cargo(root, *args):
    return subprocess.run(["cargo", *args], cwd=root, capture_output=True, text=True, timeout=90)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy(ROOT/name, folder)
        for name in ("src", "examples", "evidence"):
            shutil.copytree(ROOT/name, folder/name)
        args = ("test", "--offline", "--locked", "--all-targets", "--no-fail-fast")
        clean = cargo(folder, *args)
        if clean.returncode:
            raise SystemExit(clean.stdout + clean.stderr)
        replay = cargo(folder, "run", "--offline", "--locked", "--example", "replay")
        if replay.returncode or replay.stdout != (ROOT/"evidence/serialized.txt").read_text():
            raise SystemExit("serialized replay drift " + replay.stderr)
        print(f"{len(replay.stdout.splitlines())} archived schedules reproduced")
        drain = cargo(folder, "run", "--offline", "--locked", "--example", "drain")
        if drain.returncode or drain.stdout != (ROOT/"evidence/drain.txt").read_text():
            raise SystemExit("closure replay drift " + drain.stderr)
        print(drain.stdout.splitlines()[0])
        lib = folder/"src/lib.rs"
        original = lib.read_text()
        for old, replacement, failed in FAULTS:
            if original.count(old) != 1:
                raise SystemExit("mutation target changed: " + old)
            lib.write_text(original.replace(old, replacement))
            run = cargo(folder, *args)
            if run.returncode != 101 or f"{failed} ... FAILED" not in run.stdout:
                raise SystemExit(f"missing expected failure for {old}\n{run.stdout}{run.stderr}")
            print(f"{failed} caught mutation of {old}")


if __name__ == "__main__":
    main()

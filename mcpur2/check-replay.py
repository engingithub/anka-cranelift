"""FM16.01–06. Build without Anka, replay the archive and require specific failing tests."""
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
INBOX = [
    ("if earlier == Some(event)", "if false", "reject_foreign_and_repeated_finals"),
    ("posted.0 != self.worker.machine || ", "", "reject_foreign_and_repeated_finals"),
    ("self.check_key(key)?;", "", "reject_out_of_order_and_stale_attempts"),
    ("end <= previous", "end <= prefix", "reject_out_of_order_and_stale_attempts"),
    ("self.apply_event(head)?;", "", "retained_matrix"),
    ("self.inbox.0[1].take()", "None", "retained_matrix"),
    ("if acks[port as usize]", "if false", "already_applied_receipts_are_rejected"),
    ("if n == self.inbox.0.len()", "if n == 1", "retained_matrix"),
]
EXECUTOR = [
    ("self.queued.is_some() || ", "", "fence_matrix"),
    ("self.executing.is_some() || ", "", "fence_matrix"),
    (" || self.completed.is_some()", "", "fence_matrix"),
    ("if self.pipeline.completed.is_some()", "if false", "stalled_status_and_stale_tokens_cannot_overwrite_work"),
    ("if stop.0 != self.worker", "if false", "executor_fence_leaves_device_ticket_live"),
    ("let result = self.apply(request.key, request.command);",
     "let result = Ok(());", "revocation_is_rechecked_at_commit"),
    ("Disposition::Completed(token, status)", "Disposition::Cancelled(token)", "fence_matrix"),
    ("if self.pipeline.queued.is_some()", "if false", "stalled_status_and_stale_tokens_cannot_overwrite_work"),
]
RESTART = [
    ("if self.buffered() != 0", "if false", "retained_matrix"),
    ("self.pipeline.require_empty()?;\n        self.execution = Execution::Fenced;",
     "self.execution = Execution::Fenced;", "fence_matrix"),
    ("if self.execution != Execution::Fenced", "if false", "restart_matrix"),
    ("if owner != self.worker.owner", "if false", "restart_matrix"),
    ("if w != self.worker", "if false", "restart_matrix"),
    ("if stop.0 != self.worker", "if false", "stale_stop_cannot_authorize_a_later_resume"),
    ("if posted.0 != self.worker.machine", "if false", "isolated_work_survives_suspension"),
    ("if self.active != Some(key)", "if false", "isolated_work_survives_suspension"),
    ("self.execution = Execution::Suspended;", "self.pending = None; self.execution = Execution::Suspended;", "restart_matrix"),
    ("if self.sink != Some(result)", "if true", "restart_matrix"),
    ("if result.key != key", "if false", "previous_attempt_cannot_consume_next_result"),
    ("if self.active.is_some()", "if false", "restart_matrix"),
]
FAULTS = [
    ("let cells = end / 8;", "let cells = end.div_ceil(8);", "recovery_matrix"),
    ("success && !timed_out && complete", "success && complete", "recovery_matrix"),
    ("self.images[0] == self.images[1]", "true", "damaged_candidate_never_publishes"),
    ("!self.live() || self.images[0] != self.images[1]", "!self.live()", "damaged_candidate_never_publishes"),
    ("Gate::Forward(id, acks)", "Gate::Forward(id, [false; 2])", "recovery_matrix"),
    ("Gate::Forward(_, [true, true])", "Gate::Forward(_, [true, _])", "recovery_matrix"),
    ("Gate::Forward(..) | Gate::Copy { .. } => return Err(Fault::Busy)",
     "Gate::Forward(..) => return Err(Fault::Busy), Gate::Copy { .. } => Outcome::Aborted", "recovery_matrix"),
    ("if end <= prefix", "if end < prefix", "stale_engine_reports_and_invalid_ranges_are_inert"),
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
        # Library tests now embed linked kernel fixtures from the sibling
        # docs tree. Preserve that layout inside the disposable build.
        folder = Path(tmp) / "mcpur2"
        folder.mkdir()
        for image in ("k2/encoder-first.bin", "k2/predicate-first.bin",
                      "k4p/user.bin", "k4l2/launch.bin"):
            path = Path("docs/evidence") / image
            (folder.parent / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT.parent / path, folder.parent / path)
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
        recovery = cargo(folder, "run", "--offline", "--locked", "--example", "recovery")
        if recovery.returncode or recovery.stdout != (ROOT/"evidence/recovery.txt").read_text():
            raise SystemExit("recovery replay drift " + recovery.stderr)
        print(recovery.stdout.strip())
        restart = cargo(folder, "run", "--offline", "--locked", "--example", "restart")
        if restart.returncode or restart.stdout != (ROOT/"evidence/restart.txt").read_text():
            raise SystemExit("restart replay drift " + restart.stderr)
        print(restart.stdout.strip())
        executor = cargo(folder, "run", "--offline", "--locked", "--example", "executor")
        if executor.returncode or executor.stdout != (ROOT/"evidence/executor.txt").read_text():
            raise SystemExit("executor replay drift " + executor.stderr)
        print(executor.stdout.strip())
        inbox = cargo(folder, "run", "--offline", "--locked", "--example", "inbox")
        if inbox.returncode or inbox.stdout != (ROOT/"evidence/inbox.txt").read_text():
            raise SystemExit("inbox replay drift " + inbox.stderr)
        print(inbox.stdout.strip())
        for name, faults in [("restart/inbox.rs", INBOX), ("restart/executor.rs", EXECUTOR), ("restart.rs", RESTART), ("lib.rs", FAULTS)]:
            lib = folder/"src"/name
            original = lib.read_text()
            for old, replacement, failed in faults:
                if original.count(old) != 1:
                    raise SystemExit("mutation target changed: " + old)
                lib.write_text(original.replace(old, replacement))
                run = cargo(folder, *args)
                if run.returncode != 101 or f"{failed} ... FAILED" not in run.stdout:
                    raise SystemExit(f"missing expected failure for {old}\n{run.stdout}{run.stderr}")
                print(f"{failed} caught mutation of {old}")
            lib.write_text(original)


if __name__ == "__main__":
    main()

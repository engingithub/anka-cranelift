"""Exercise the hosted process and memory contracts in a temporary source copy."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ANKA = Path(__file__).resolve().parents[2] / "anka"
FILTERS = (
    "anka64::os::tests::p82_", "anka64::os::tests::p84b",
    "p108_input_teardown", "p92f5_3_completion_survives_slot_reuse",
    "p92e1_recv_wait_scheduler", "anka64::fabric::tests::",
    "anka64::os::application_entry::", "anka64::os::heap_application::",
    "anka64::os::native_events::", "anka64::os::application_run::",
    "anka64::placement::", "anka64::core::tests::addressing::",
    "anka64::fabric::heap::", "anka64::scoped_pointers::heap::",
    "anka64::os::heap_work::", "anka64::os::heap_cleanup::",
)
REQUIRED = (
    "p82_spawn_two_wait_both", "p82_stale_handle_after_slot_reuse",
    "p84b1_adjacent_map_no_stitch", "p93g3_fabric_rejection_rolls_allocator_back",
    "p93g3_reused_physical_bytes_do_not_revive_stale_authority",
    "p91pre_physical_overrun_zero_mutation", "p92f5_3_completion_survives_slot_reuse",
    "tc123_nonzero_callable_entry_runs_selected_function_on_each_fresh_process",
    "a3_death_and_reuse_preserve_other_client_and_reject_old_event_alias",
)


def main():
    with tempfile.TemporaryDirectory(prefix="k4l3-") as tmp:
        work = Path(tmp)
        for name in ("src", "config", "examples", "theories", "userspace", "scripts"):
            shutil.copytree(ANKA / name, work / name)
        for name in ("Cargo.toml", "Cargo.lock", "LICENSE"):
            shutil.copyfile(ANKA / name, work / name)
        env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
        env["CARGO_TARGET_DIR"] = str(work / "target")
        result = subprocess.run(
            ["cargo", "test", "--locked", "--offline", "--lib", "--", *FILTERS],
            cwd=work, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if result.returncode:
            raise SystemExit(result.stdout)
        print(result.stdout[result.stdout.index("running "):])
        for name in REQUIRED:
            if f"::{name} ... ok" not in result.stdout:
                raise SystemExit(f"Required hosted test missing or skipped: {name}")


if __name__ == "__main__":
    main()

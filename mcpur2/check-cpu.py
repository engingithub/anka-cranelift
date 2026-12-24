"""MCPUR2.02 and MCPUR2.04–19.01. Build the standalone CPU from a clean source-only tree."""
from pathlib import Path
import hashlib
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


def check_entry(project):
    (project / "examples").mkdir()
    shutil.copy(ROOT / "examples/trap.rs", project / "examples")
    trace = run(project, "cargo", "run", "--locked", "--offline", "--quiet", "--example", "trap")
    if trace != (ROOT / "evidence/trap.txt").read_text():
        raise SystemExit(f"entry trace changed\n{trace}")
    tests = ("cargo", "test", "--locked", "--offline", "--lib")
    run(project, *tests, "boot::entry::tests")
    path = project / "src/boot/entry.rs"
    original = path.read_text()
    isolation = "switch_and_store_are_isolated"
    controls = [
        ("self.user.pc.checked_add(4)", "self.user.pc.checked_add(0)", isolation),
        ("handler.registers[SP] = d.sp", "handler.registers[SP] = self.user.registers[SP]", isolation),
        ("self.kernel.interrupts_enabled = false", "self.kernel.interrupts_enabled = true", isolation),
        ("self.kernel.bank.slot.is_some()", "false", "no_slot_exhaustion_and_capture_failure"),
        ("if !self.valid(h) {\n            return Err(Failure::Changed);",
         "if false {\n            return Err(Failure::Changed);", "invalid_and_changed_banks_do_not_publish"),
        ("self.phase = Phase::Quarantine(reason)", "self.phase = Phase::User", "late_faults_quarantine_saved_caller"),
        ("Some(&value.to_le_bytes())", "Some(&0u64.to_le_bytes())", isolation),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"entry mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        name = "boot::entry::tests::" + test
        out = run(project, *tests, name, expect=101)
        if f"test {name} ... FAILED" not in out:
            raise SystemExit(f"entry mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} entry mutations detected")


def check_return(project):
    shutil.copy(ROOT / "examples/eret.rs", project / "examples")
    trace = run(project, "cargo", "run", "--locked", "--offline", "--quiet", "--example", "eret")
    if trace != (ROOT / "evidence/eret.txt").read_text():
        raise SystemExit(f"return trace changed\n{trace}")
    tests = ("cargo", "test", "--locked", "--offline", "--lib")
    prefix = "boot::entry::eret::tests::"
    run(project, *tests, prefix)
    path = project / "src/boot/entry/eret.rs"
    original = path.read_text()
    auth = "reject_wrong_authority_or_modified_image"
    target = "reject_revoked_or_unfetchable_target"
    controls = [
        ("self.phase != Phase::Service", "false", auth),
        ("h.context != self.context", "false", auth),
        ("self.protected != Some(h)", "false", auth),
        ("Access::Fetch, offset, 4", "Access::Fetch, offset, 1", target),
        ("if sp & 7 != 0", "if false", target),
        ("self.written & self.policy.lanes", "self.written", "filter_written_scalar_results"),
        ("self.guard(h).map_err(|_| Failure::Publication)?;", "", "publication_rechecks_grants"),
        ("self.kernel.bank.slot = None;", "", "consume_once_and_fetch_normally"),
        ("self.phase = Phase::User;", "self.phase = Phase::User; self.irq.timer = false;",
         "consume_once_and_fetch_normally"),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"return mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, prefix + test, expect=101)
        if f"test {prefix}{test} ... FAILED" not in out:
            raise SystemExit(f"return mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} return mutations detected")


def check_rom(project, exe):
    # Only the finished ROM crosses into the standalone execution test.
    for name in ("boot.rom", "boot.txt"):
        shutil.copy(ROOT / "evidence" / name, project / "evidence")
    trace = run(project, exe, "--rom", "evidence/boot.rom")
    if trace != (ROOT / "evidence/boot.txt").read_text():
        raise SystemExit(f"boot trace changed\n{trace}")
    tests = ("cargo", "test", "--locked", "--offline", "--test", "rom")
    run(project, *tests)
    path = project / "src/boot/entry/rom.rs"
    original = path.read_text()
    controls = [
        ("d.reset_pc = field(16)", "d.reset_pc = 0", "linked_round_trip"),
        ("Cpu::new(pc, text.generation())", "Cpu::new(4, text.generation())", "guest_controls_entry"),
        ("user.registers[SP] = sp", "user.registers[SP] = 8192", "guest_controls_entry"),
        ("if pc & 3 != 0", "if false", "reset_rejects_bad_device_writes"),
        ("base + k + u + peer_size != bytes.len()", "base + k + u + peer_size > bytes.len()", "malformed_rom_fails_before_reset"),
        ("for _ in 0..budget", "for _ in 0..=budget", "guest_controls_entry"),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"ROM mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, test, expect=101)
        if f"test {test} ... FAILED" not in out:
            raise SystemExit(f"ROM mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} ROM mutations detected")


def check_policy(project, exe):
    # One executable for both images. No host option supplies the policy.
    for n in (1, 2):
        name = f"policy-{n}"
        image = project / "evidence" / f"{name}.rom"
        shutil.copy(ROOT / "evidence" / image.name, image)
        trace = run(project, exe, "--rom", str(image), "--budget", "34")
        if trace != (ROOT / "evidence" / f"{name}.txt").read_text():
            raise SystemExit(f"changed {name} trace")
        run(project, exe, "--rom", str(image), "--budget", "33", expect=3)
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "policy")
    run(project, *tests, "--lib", "event_read_requires_intact_frame")
    controls = [
        ("(false, 1) => !cpu.flags.z", "(false, 1) => cpu.flags.z", "only_guest_comparison_changes"),
        ("lhs.wrapping_sub(rhs)", "lhs.wrapping_add(rhs)", "only_guest_comparison_changes"),
        ("offset * 4", "offset * 2", "only_guest_comparison_changes"),
        ("0x9028 if h.cause == Cause::Trap(self.policy.trap)", "0x9028", "reject_unbound_or_out_of_range_reads"),
        ("self.authenticate(h)?;\n        let word", "let word", "event_read_requires_intact_frame"),
    ]
    for old, new, test in controls:
        path = project / ("src/boot/entry/common.rs" if test == "only_guest_comparison_changes"
                          else "src/boot/entry/eret.rs")
        original = path.read_text()
        if original.count(old) != 1:
            raise SystemExit(f"policy mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        if test == "event_read_requires_intact_frame":
            target = ("--lib", "boot::entry::eret::tests::" + test)
        else:
            target = ("--test", "policy", test)
        out = run(project, *tests, *target, expect=101)
        if f"test {target[-1]} ... FAILED" not in out:
            raise SystemExit(f"policy mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} policy mutations detected")


def check_timer(project, exe):
    shutil.copy(ROOT / "evidence/timer.rom", project / "evidence")
    args = (exe, "--rom", "evidence/timer.rom", "--budget")
    if run(project, *args, "39") != (ROOT / "evidence/timer.txt").read_text():
        raise SystemExit("timer trace changed")
    run(project, *args, "38", expect=3)
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "timer")
    prefix = "boot::entry::interrupts::tests::"
    run(project, *tests, "--lib", prefix)
    path = project / "src/boot/entry/interrupts.rs"
    original = path.read_text()
    controls = [
        ("!self.user_interrupts", "false", "preserve_mask_and_expiry_during_syscall"),
        ("self.irq.device_turn = !self.irq.device_turn", "self.irq.device_turn = false",
         "tie_rotation_and_masked_arrivals"),
        ("self.irq.timer = false;", "self.irq.timer = false; self.irq.device = false;",
         "tie_rotation_and_masked_arrivals"),
        ("self.phase = Phase::Quarantine(e);", "self.irq.timer = false; self.phase = Phase::Quarantine(e);",
         "failed_delivery_does_not_acknowledge"),
        ("self.irq.switch = true", "self.irq.switch = false", "failed_switch_keeps_both_contexts_and_new_arrivals"),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"timer mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, "--lib", prefix + test, expect=101)
        if f"test {prefix}{test} ... FAILED" not in out:
            raise SystemExit(f"timer mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} interrupt mutations detected")


def check_processes(project, exe):
    shutil.copy(ROOT / "evidence/processes.rom", project / "evidence")
    args = (exe, "--rom", "evidence/processes.rom", "--budget")
    if run(project, *args, "43") != (ROOT / "evidence/processes.txt").read_text():
        raise SystemExit("isolated process trace changed")
    run(project, *args, "42", expect=3)
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "processes")
    prefix = "boot::entry::process::tests::"
    run(project, *tests, "--lib", prefix)
    path = project / "src/boot/entry/process.rs"
    original = path.read_text()
    controls = [
        ("other != &self.saved", "false", "foreign_saved_state_is_rejected"),
        ("context != expected", "false", "foreign_saved_state_is_rejected"),
        ("text.owner != Some(expected)", "false", "reject_foreign_map_and_stale_grant"),
        ("stack.owner != Some(expected)", "false", "reject_foreign_map_and_stale_grant"),
        ("!ready(stack)", "false", "reject_foreign_map_and_stale_grant"),
        ("if let Some(pair) = &self.pair", "if let Some(pair) = None::<&Pair>",
         "active_map_checked_before_fetch"),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"process mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, "--lib", prefix + test, expect=101)
        if f"test {prefix}{test} ... FAILED" not in out:
            raise SystemExit(f"process mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} process mutations detected")


def check_console(project, exe):
    shutil.copy(ROOT / "evidence/console.rom", project / "evidence")
    args = (exe, "--rom", "--console", "evidence/console.rom", "--budget")
    result = subprocess.run([*args, "119"], cwd=project, capture_output=True,
                            check=True, timeout=10)
    if result.stdout != (ROOT / "evidence/console.out").read_bytes():
        raise SystemExit("UART bytes changed")
    if result.stderr != (ROOT / "evidence/console.txt").read_bytes():
        raise SystemExit("console trace changed")
    partial = subprocess.run([*args, "6"], cwd=project, capture_output=True, timeout=10)
    if (partial.returncode != 3 or partial.stdout != b"A" or
            partial.stderr != b"".join(result.stderr.splitlines(True)[:6])):
        raise SystemExit("partial boot lost a retired UART write or its trace")
    run(project, *args, "118", expect=3)
    run(project, exe, "--console", expect=2)
    tests = ("cargo", "test", "--locked", "--offline", "--test", "console")
    run(project, *tests)
    path = project / "src/boot/entry/uart.rs"
    original = path.read_text()
    controls = [
        ("self.tx.len() < DEPTH", "self.tx.len() <= DEPTH", "invalid_mmio_does_not_emit"),
        ("u8::try_from(value).ok()?", "value as u8", "invalid_mmio_does_not_emit"),
        ("self.tx.pop_front()", "self.tx.pop_back()", "backpressure_is_bounded_and_fifo"),
        ("is_some_and(sink)", "is_some_and(|b| { sink(b); true })",
         "backpressure_is_bounded_and_fifo"),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"UART mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, test, expect=101)
        if f"test {test} ... FAILED" not in out:
            raise SystemExit(f"UART mutation escaped {test}: {old}")
    path.write_text(original)
    print(f"{len(controls)} UART mutations detected")


def check_nested(project, exe):
    for name in ("nested.rom", "timer.rom"):
        shutil.copy(ROOT / "evidence" / name, project / "evidence")
    args = (exe, "--rom", "evidence/nested.rom", "--budget")
    if run(project, *args, "218") != (ROOT / "evidence/nested.txt").read_text():
        raise SystemExit("compiled nested trace changed")
    run(project, *args, "217", expect=3)
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "nested")
    prefix = "boot::entry::common::tests::"
    run(project, *tests, "--lib", prefix)
    denied = "denied_control_is_atomic"
    controls = [
        ("common", "cpu.registers[LR] != pc", "false", denied),
        ("common", "generation != code.generation()", "false", denied),
        ("common", "target(next)?;", "", denied),
        ("common", ">= MAX_CALLS", "> MAX_CALLS", denied),
        ("common", "n % width == 0", "true", "stack_wrap_alignment_and_extent"),
        ("common", ".checked_add(rhs as i64)", ".checked_sub(rhs as i64)",
         "checked_add_preserves_state_on_overflow"),
        ("eret", "self.kernel.cpu.call_depth() != 0", "false",
         "no_privilege_escape_or_unbalanced_return"),
        ("rom", "addr == PORT + 16 && kernel.cpu.call_depth() != 0", "false",
         "no_privilege_escape_or_unbalanced_return"),
    ]
    for module, old, new, test in controls:
        path = project / f"src/boot/entry/{module}.rs"
        original = path.read_text()
        if original.count(old) != 1:
            raise SystemExit(f"nested mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        target = ("--lib", prefix + test) if module == "common" else ("--test", "nested", test)
        out = run(project, *tests, *target, expect=101)
        if f"test {target[-1]} ... FAILED" not in out:
            raise SystemExit(f"nested mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} nested mutations detected")


def check_handoff(project, exe):
    for name in ("handoff.rom", "boot.rom"):
        shutil.copy(ROOT / "evidence" / name, project / "evidence")
    args = (exe, "--rom", "--dev-board", "evidence/handoff.rom", "--budget")
    if run(project, *args, "73") != (ROOT / "evidence/handoff.txt").read_text():
        raise SystemExit("boot handoff trace changed")
    run(project, *args, "72", expect=3)
    for options in (("--rom", "evidence/handoff.rom"), ("--dev-board",),
                    ("--rom", "--dev-board", "evidence/boot.rom")):
        if run(project, exe, *options, expect=2):
            raise SystemExit("board mismatch executed guest code")
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "handoff")
    revoked = "boot::entry::handoff::tests::dirty_ram_and_revoked_bindings"
    run(project, *tests, "--lib", revoked)
    path = project / "src/boot/entry/handoff.rs"
    original = path.read_text()
    startup = "startup_must_establish_stack_sections_and_vector"
    controls = [
        ("field(48) != self.epoch", "false", "board_authority_is_external"),
        ("self.devices != REQUIRED", "false", "board_authority_is_external"),
        ("field(offset) != end", "false", "reject_map_and_image_before_reset"),
        ("!self.data.images[0].initialized.iter().all(|b| *b)", "false", startup),
        ("if self.installed", "if false", startup),
        ("|| pc != self.read(TABLE + 24)?", "|| false", startup),
        ("value != self.read(TABLE + 136)?", "false", startup),
        ("!ready(&self.data)", "false", revoked),
        ("k.cpu.registers[SP] != k.descriptor.sp", "false", startup),
    ]
    for old, new, test in controls:
        # The SP guard is repeated at vector install and launch.
        occurrences = 2 if old.startswith("k.cpu.registers") else 1
        if original.count(old) != occurrences:
            raise SystemExit(f"handoff mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        target = ("--lib", test) if test == revoked else ("--test", "handoff", test)
        out = run(project, *tests, *target, expect=101)
        if f"test {test} ... FAILED" not in out:
            raise SystemExit(f"handoff mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} handoff mutations detected")


def check_guest_fabric(project, exe):
    for name in ("fabric.rom", "handoff.rom"):
        shutil.copy(ROOT / "evidence" / name, project / "evidence")
    args = (exe, "--rom", "--fabric-board", "evidence/fabric.rom", "--budget")
    if run(project, *args, "99") != (ROOT / "evidence/fabric.txt").read_text():
        raise SystemExit("guest Fabric trace changed")
    run(project, *args, "98", expect=3)
    for board in ((), ("--dev-board",), ("--dev-board", "--fabric-board")):
        if run(project, exe, "--rom", *board, "evidence/fabric.rom", expect=2):
            raise SystemExit("wrong board accepted Fabric authority")
    tests = ("cargo", "test", "--offline", "--locked")
    run(project, *tests, "--test", "guest_fabric")
    for module in ("grants", "protected"):
        run(project, *tests, "--lib", f"boot::entry::{module}::tests::")
    pin = "pinned_release_and_delayed_completion"
    spill = "forged_or_stale_spill_cannot_publish"
    controls = [
        ("grants", "cmd >> 8 != u64::from(self.generation)", "false", pin),
        ("grants", "stack.last = self.last[1];", "", pin),
        ("grants", "code.sealed = false;", "", "no_write_execute_alias"),
        ("grants", "self.state != State::Mapped", "false", "no_write_execute_alias"),
        ("protected", "f.generation != stack.generation()", "false", spill),
        ("protected", "f.owner != self.context", "false", spill),
        ("protected", "bytes[8..] != b.to_le_bytes()", "false", spill),
        ("protected", "width > 16 - pos as usize", "false", "arithmetic_respects_local_width_and_alignment"),
        ("eret", "staged.clear_kind(rd);", "", "result_lane_removes_authority"),
        ("eret", "if self.user.tagged(0)", "if false", "move_carries_kind_and_scalar_export_cannot_read_pointer"),
    ]
    for module, old, new, test in controls:
        path = project / f"src/boot/entry/{module}.rs"
        original = path.read_text()
        if original.count(old) != 1:
            raise SystemExit(f"Fabric mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        if module == "eret" or test.startswith("arithmetic_"):
            target = ("--test", "guest_fabric", test)
        else:
            target = ("--lib", f"boot::entry::{module}::tests::{test}")
        out = run(project, *tests, *target, expect=101)
        if f"test {target[-1]} ... FAILED" not in out:
            raise SystemExit(f"Fabric mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} guest Fabric mutations detected")


def check_schedule(project, exe):
    for name, steps in [("schedule", 226), ("immediate", 206)]:
        rom = f"evidence/{name}.rom"
        shutil.copy(ROOT / rom, project / "evidence")
        args = (exe, "--rom", "--schedule-board", rom, "--budget")
        if run(project, *args, str(steps)) != (ROOT / f"evidence/{name}.txt").read_text():
            raise SystemExit(f"{name} trace changed")
        run(project, *args, str(steps - 1), expect=3)
        run(project, exe, "--rom", "--fabric-board", rom, expect=2)
    tests = ("cargo", "test", "--offline", "--locked")
    run(project, *tests, "--test", "guest_schedule")
    prefix = "boot::entry::process::lifecycle::"
    run(project, *tests, "--lib", prefix)
    source = project / "src/boot/entry/process.rs"
    original = source.read_text()
    stale = "reject_stale_queue_and_stopped_dispatch"
    fail = "failed_return_keeps_both_contexts"
    controls = [
        ("cmd >> 8 != g", "false", stale),
        ("cmd >> 8 != g || self.irq.switch", "cmd >> 8 != g", stale),
        ("&& syscall && slot.stopped", "&& syscall", stale),
        ("&& !slot.stopped\n", "&& true\n", stale),
        ("slot.last = [text.last, stack.last]", "slot.last = [[0; 2]; 2]",
         "pin_and_delayed_reply_across_two_lifetimes"),
        ("p.published(pair.generations[0])", "true", fail),
        ("(!self.irq.switch", "(false", fail),
        ("pair.generations[1] != u64::from(slot.generation)", "false", fail),
    ]
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"schedule mutation target changed: {old}")
        source.write_text(original.replace(old, new))
        out = run(project, *tests, "--lib", prefix + test, expect=101)
        if f"test {prefix}{test} ... FAILED" not in out:
            raise SystemExit(f"schedule mutation escaped {test}: {old}")
    source.write_text(original)
    print(f"{len(controls)} schedule mutations detected")


def check_integrated(project, exe):
    for name in ("integrated.rom", "rust-call.rom", "output.rs"):
        shutil.copy(ROOT / "evidence" / name, project / "evidence")
    args = (exe, "--rom", "--console", "--kernel-board", "evidence/integrated.rom", "--budget")
    boot = subprocess.run([*args, "526"], cwd=project, capture_output=True,
                          check=True, timeout=10)
    if boot.stdout != (ROOT / "evidence/integrated.out").read_bytes():
        raise SystemExit("unexpected integrated UART output")
    if boot.stderr != (ROOT / "evidence/integrated.txt").read_bytes():
        raise SystemExit("integrated kernel trace changed")
    run(project, *args, "525", expect=3)
    call = run(project, exe, "--rom", "evidence/rust-call.rom", "--budget", "35")
    if call != (ROOT / "evidence/rust-call.txt").read_text():
        raise SystemExit("Rust-to-C trace changed")
    tests = ("cargo", "test", "--locked", "--offline")
    quota = "boot::entry::handoff::quota::linked_policy_matches_native_rust"
    run(project, *tests, "--lib", quota)
    run(project, *tests, "--test", "integrated")
    prefix = "initialized_prefix_checked_before_first_byte"
    controls = [
        ("protected", "initialized[BASE..CELL].fill(false)", "initialized[BASE..CELL].fill(true)", prefix),
        ("protected", ".take_while(|b| **b)", ".take_while(|_| true)", prefix),
        ("common", "cpu.flags.c && !cpu.flags.z", "cpu.flags.c", quota),
        ("common", "op == 0x11 || op == 0x02", "op == 0x11", quota),
        ("eret", "self.request_word(addr)?", "0", "console_and_processes"),
    ]
    for module, old, new, test in controls:
        path = project / f"src/boot/entry/{module}.rs"
        original = path.read_text()
        if original.count(old) != 1:
            raise SystemExit(f"kernel mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        target = ("--lib", test) if test == quota else ("--test", "integrated", test)
        out = run(project, *tests, *target, expect=101)
        if f"test {test} ... FAILED" not in out:
            raise SystemExit(f"kernel mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} kernel mutations detected")


def check_storage(project, exe):
    for mode in ("install", "upgrade", "verify"):
        shutil.copy(ROOT / f"evidence/storage-{mode}.rom", project / "evidence")
    tests = ("cargo", "test", "--locked", "--offline")
    run(project, *tests, "--test", "storage")
    guard = "boot::entry::block::tests::bounded_words_and_short_read_scrub"
    run(project, *tests, "--lib", guard)
    disk = project / "scratch.disk"
    # Each process starts with fresh volatile state. Retain only disk bytes.
    for mode, version, budget in [("install", 1, 4346), ("install", 1, 2130),
                                  ("upgrade", 2, 5900), ("verify", 2, 2114)]:
        result = subprocess.run([exe, "--rom", "--disk", disk, "--console", "--budget",
                                 str(budget), f"evidence/storage-{mode}.rom"],
                                cwd=project, capture_output=True, check=True, timeout=10)
        if result.stdout != f"Anka64\nfs{version}\nI\nK\n".encode():
            raise SystemExit("wrong storage boot output")
        if not result.stderr.endswith(b"-> Halted\n") or b" R0=42 -> User" not in result.stderr:
            raise SystemExit("storage boot did not finish init")
    if disk.read_bytes() != (ROOT / "evidence/storage-verify.rom").read_bytes()[-3072:]:
        raise SystemExit("guest publication mismatch")
    run(project, exe, "--rom", "--disk", str(disk), "evidence/integrated.rom", expect=2)
    controls = [
        ("lba >= self.media.sectors()", "lba > self.media.sectors()", guard),
        ("n % 8 == 0", "true", guard),
        ("read && self.status != SECTOR as u64", "false", guard),
        ("self.status = n as u64", "self.status = SECTOR as u64", "short_reads_and_full_media_do_not_publish"),
    ]
    path = project / "src/boot/entry/block.rs"
    original = path.read_text()
    for old, new, test in controls:
        if original.count(old) != 1:
            raise SystemExit(f"block mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        target = ("--lib", test) if test == guard else ("--test", "storage", test)
        out = run(project, *tests, *target, expect=101)
        if f"test {test} ... FAILED" not in out:
            raise SystemExit(f"block mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} block mutations detected")


def check_byte_access(project):
    tests = ("cargo", "test", "--locked", "--offline", "--lib")
    run(project, *tests, "protected::byte::tests")
    path = project / "src/boot/entry/protected/byte.rs"
    original = path.read_text()
    atomic = "no_publication_on_stale_grant_tag_or_operand"
    geometry = "seal_checks_geometry_and_records_independent_of_order"
    controls = [
        ("stack.images[0].tags[off / 8] ||", "false ||", atomic),
        ("|| c.tagged(4)", "|| false", atomic),
        ("|| c.tagged(0)", "|| false", atomic),
        ("|| f.generation != stack.generation()", "|| false", atomic),
        ("|| p.position != 0", "|| false", atomic),
        ("|| n > 255", "|| false", "byte_boundaries_and_ordinary_access_are_distinct"),
        ("|| image[pc..pc + 4] != word.to_le_bytes()", "|| false", geometry),
        ("|| fields.next() != Some(u64::MAX)", "|| false", geometry),
    ]
    for old, new, test in controls:
        print(f"Testing BA155 guard {old}")
        if original.count(old) != 1:
            raise SystemExit(f"BA155 mutation target changed: {old}")
        path.write_text(original.replace(old, new))
        out = run(project, *tests, test, expect=101)
        if f"protected::byte::tests::{test} ... FAILED" not in out:
            raise SystemExit(f"BA155 mutation escaped {test}: {old}")
        path.write_text(original)
    print(f"{len(controls)} BA155 mutations detected")


def check_resource_guards(project):
    path = project / "src/boot/entry/resources.rs"
    original = path.read_text()
    controls = [
        ("root != 1", "false"),
        (".filter(|b| b.domain == d)", ""),
        ("room(18, self.domains.len())", "true"),
        ("room(19, self.maps.len())", "true"),
        ("room(20, self.banks.len())", "true"),
        ("|| r & obj.rights != r", ""),
        ("|| end > LIMIT", ""),
        ("|| off.checked_add(n)? > obj.len", ""),
        ("6 if bound?.phase == Phase::Published", "6 if bound.is_some()"),
        ("&& bound?.event == e", ""),
        ("&& bound?.read.is_none()", ""),
        ("&& bound?.cause != 3", ""),
        ("m.domain == d && va >= m.va", "va >= m.va"),
    ]
    try:
        for old, new in controls:
            if original.count(old) != 1:
                raise SystemExit(f"K4L.3b mutation drift: {old}")
            path.write_text(original.replace(old, new))
            result = run(project, "cargo", "test", "--locked", "--offline",
                         "--test", "k4l3b", expect=101)
            if " ... FAILED" not in result:
                raise SystemExit(f"K4L.3b guard removal did not fail a test: {old}")
    finally:
        path.write_text(original)
    print(f"{len(controls)} K4L.3b mutations detected")


def check_launch(project):
    path = project / "src/boot/entry/contexts/launch.rs"
    original = path.read_text()
    controls = [
        ("p[65..68] != p[76..79]", "false"),
        ("&& d.grants[i] == 0", ""),
        ("&& !d.mapped[i]", ""),
        ("&& p[72] == d.grants[i]", ""),
        ("&& p[73] == p[69]", ""),
        ("d.mapped == [true, true]", "d.mapped[0]"),
        ("6 if d.published &&", "6 if"),
        ("6 if d.published && p[72] == d.context", "6 if d.published"),
        ("7 if d.published && p[72] == d.context", "7 if d.published"),
        ("8 if !d.published", "8"),
    ]
    try:
        for guard, replacement in controls:
            if original.count(guard) != 1:
                raise SystemExit(f"launch mutation drift: {guard}")
            path.write_text(original.replace(guard, replacement))
            out = run(project, "cargo", "test", "--locked", "--offline",
                      "--test", "k4l", "guest_creates_retires_and_reuses_one_slot", expect=101)
            if "test guest_creates_retires_and_reuses_one_slot ... FAILED" not in out:
                raise SystemExit(f"launch mutation escaped: {guard}")
    finally:
        path.write_text(original)
    print(f"{len(controls)} K4L.2 mutations detected")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "mcpur2"
        project.mkdir()
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy(ROOT / name, project)
        for name in ("src", "tests"):
            shutil.copytree(ROOT / name, project / name)
        # Copy the pinned kernel inputs only. Never invoke the compiler
        # backend or linker to replace a failing acceptance fixture.
        k2 = project.parent / "docs/evidence/k2"
        k2.mkdir(parents=True)
        for name, digest in [
            ("is_schedulable.aom", "62b9adbaf3465c689f7230c95ea3f42be3184e17446d413fb7c4da9c515abc35"),
            ("predicate-first.bin", "0b553715a1df5d35cf88aaebb67beabcc7477264736a78b89191d8acc6d0daff"),
            ("process-first.bin", "0ad7902a353bc28f72b2b5112c3118c718fc28995ae4e1cd9c1c71b6d6353aaf"),
            ("schedule.tsv", "de706b69320f5155ffdb17fa9cfc56337c7bb4ec62c680f181783c3853e99fea"),
            ("encode_wait_result.aom", "f8ebafe3ab74cd1f3b6c809125bd3ca41ff65bad43c537484423e87bf6b4919a"),
            ("encoder-first.bin", "55b72c56552b1df65e5fb223b54a3f35e9346849ab7d5244e927588d314ef3f4"),
            ("caller-first.bin", "3b844a25b6b5d62394c9109969a3fca0ff3fc869f4992e36b26fec770f71a114"),
        ]:
            shutil.copy(ROOT.parent / "docs/evidence/k2" / name, k2)
            if hashlib.sha256((k2 / name).read_bytes()).hexdigest() != digest:
                raise SystemExit(f"K2 binary changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "wait_result")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "schedule")
        print("K2 encoder and scheduler predicate passed both link orders")
        k3 = k2.parent / "k3"
        k3.mkdir()
        for name, digest in [
            ("init.bin", "f721e56d6373068f4bb06d43bbd2b28eb92d21051083f1b47d7b0072fe1ec80f"),
            ("kernel.bin", "580a997815a2c95f4ee0b066aa9257c1fe83e9d6431b79439b1f6b9ffe2a4c20"),
            ("cases.txt", "3687a6ac2b891308001300a747fd82b4e046378ce957868561b02da93c2a2ca1"),
            ("reference.tsv", "192363ed58c8274edea31338f3e7d4721754d5687a04cb24fe744e9e28a49bf0"),
        ]:
            shutil.copy(ROOT.parent / "docs/evidence/k3" / name, k3)
            if hashlib.sha256((k3 / name).read_bytes()).hexdigest() != digest:
                raise SystemExit(f"K3 input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "service")
        print("K3 boot, trap, protected write and ERET passed")
        k4 = k2.parent / "k4"
        k4.mkdir()
        for name, digest in [
            ("entries.txt", "72d48d6c157dfb6b4b1ecffee502592ba0f172624a7cac416350eb5fe696a896"),
            ("system.bin", "bd1225df419f77694c76e036e862220f8f3b971576a8a1c515c1e7ac218485a9"),
            ("reference.tsv", "9a95b11b0a2125b6fd01f8eacfbf3c5bb2bc2f5cdaed3d9baccee7e4082d0c0d"),
        ]:
            shutil.copy(ROOT.parent / "docs/evidence/k4" / name, k4)
            if hashlib.sha256((k4 / name).read_bytes()).hexdigest() != digest:
                raise SystemExit(f"K4 input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "k4")
        print("K4 process and memory traces passed")
        k4p = k2.parent / "k4p"
        k4p.mkdir()
        for line in (ROOT.parent / "docs/K4P.sha256").read_text().splitlines():
            digest, path = line.split()
            name = Path(path).name
            if name in ("user.bin", "kernel.bin", "reference.tsv"):
                shutil.copy(ROOT.parent / "docs/evidence/k4p" / name, k4p)
                if hashlib.sha256((k4p / name).read_bytes()).hexdigest() != digest:
                    raise SystemExit(f"K4P input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "k4p")
        k4l = k2.parent / "k4l2"
        k4l.mkdir()
        for name, digest in [
            ("launch.bin", "3e5882fa97e00686434e9f71e5cbd8fd4009ab6d6ad7c7bd23578750c02a1260"),
            ("launch.trace", "fd53ae8202822ce6e54564f14a5e8adc2cd82da3ac9bc0301199c70c1e4c174c"),
        ]:
            shutil.copy(ROOT.parent / "docs/evidence/k4l2" / name, k4l)
            if hashlib.sha256((k4l / name).read_bytes()).hexdigest() != digest:
                raise SystemExit(f"K4L.2 input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "k4l")
        check_launch(project)
        resources = k2.parent / "k4l3b"
        resources.mkdir()
        for name, digest in [
            ("large.bin", "efc99e162289405e3e3ab5905ff78e8ac0537b92b425693226784f4d31de266e"),
            ("maps.bin", "c7f1122ad3cb45f4efe6aa682ba4253712e05ee85c50719bc0165a478dbbd19d"),
            ("profiles.txt", "385d83dae51208a73076830aed43dee73e8a074b101167f51cfa605211b4d090"),
            ("small.bin", "6ba5cc493f1c73d3266eda64bd45a4c02b93be011a97d6a52e0e4cb5d84507e5"),
            ("switch.bin", "21fc6e4fd51865fbe3c55e5236fdcefb6978579edf06e935785c1210c7134d37"),
        ]:
            shutil.copy(ROOT.parent / "docs/evidence/k4l3b" / name, resources)
            if hashlib.sha256((resources / name).read_bytes()).hexdigest() != digest:
                raise SystemExit(f"K4L.3b input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "k4l3b")
        check_resource_guards(project)
        print("K4L.3b machine resource profiles passed")
        k4b = k2.parent / "k4b"
        k4b.mkdir()
        for line in (ROOT.parent / "docs/K4B.sha256").read_text().splitlines():
            digest, path = line.split()
            name = Path(path).name
            if name in ("user.bin", "kernel.bin", "reference.tsv"):
                shutil.copy(ROOT.parent / "docs/evidence/k4b" / name, k4b)
                if hashlib.sha256((k4b / name).read_bytes()).hexdigest() != digest:
                    raise SystemExit(f"K4B input changed: {name}")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "k4b")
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
        for name in ("ba155.rom", "ba155.disk"):
            shutil.copy(ROOT / "evidence" / name, project / "evidence")
        # Library tests compile both embedded profiles before any filter runs.
        shutil.copy(ROOT / "evidence/fabric.rom", project / "evidence")
        shutil.copy(ROOT / "evidence/schedule.rom", project / "evidence")
        check_integrated(project, exe)
        run(project, "cargo", "test", "--locked", "--offline", "--lib", "protected_resume_checks_hidden")
        print("K4P protected timer replay and event integrity passed")
        shutil.copy(ROOT / "evidence/shell.rom", project / "evidence")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "shell")
        run(project, "cargo", "test", "--locked", "--offline", "--lib", "uart::tests")
        shell = [exe, "--rom", "--console", "--stdin", "--budget", "5000", "evidence/shell.rom"]
        result = subprocess.run(shell, cwd=project, input=b"help\necho Anka64\nexit\n",
                                capture_output=True, timeout=10, check=True)
        if result.stdout != b"anka> help echo exit\nanka> Anka64\nanka> ":
            raise SystemExit("unexpected shell output")
        run(project, exe, "--stdin", expect=2)
        run(project, exe, "--rom", "--console", "--budget", "500", "evidence/shell.rom", expect=3)
        print("guest console input and command parsing passed")
        check_byte_access(project)
        check_storage(project, exe)
        for name in ("admit.disk", "admit.rom"):
            shutil.copy(ROOT / "evidence" / name, project / "evidence")
        run(project, "cargo", "test", "--locked", "--offline", "--test", "admission")
        trace = run(project, exe, "--rom", "--admit", "evidence/admit.disk",
                    "--budget", "200000", "evidence/admit.rom")
        if "[0x9de8]=0xa8" not in trace or "R0=42 -> User" not in trace or not trace.endswith("-> Halted\n"):
            raise SystemExit("guest linker or admitted init did not finish")
        byte_args = (exe, "--rom", "--ba155", "evidence/ba155.disk",
                     "--budget", "300000", "evidence/ba155.rom")
        trace = run(project, *byte_args)
        if "R0=255 -> User" not in trace or not trace.endswith("-> Halted\n"):
            raise SystemExit("BA155 marked instruction boot failed")
        run(project, exe, "--rom", "--admit", "evidence/ba155.disk",
            "evidence/ba155.rom", expect=2)
        print("guest linker, protected admission and BA155 passed")
        check_schedule(project, exe)
        check_guest_fabric(project, exe)
        run(project, "cargo", "test", "--locked", "--offline", "--lib", "boot::tests")
        check_handoff(project, exe)
        check_nested(project, exe)
        check_console(project, exe)
        check_processes(project, exe)
        check_timer(project, exe)
        check_policy(project, exe)
        check_rom(project, exe)
        check_entry(project)
        check_return(project)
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

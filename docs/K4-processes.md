# K4 · Guest process and memory management

**[Acceptance level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance)
for one two-process system image.** MCPUR, MCPUR2 and standalone QEMU
matched on 30 runs, 118,882 fetched instructions (including rejected accesses)
and 695 timer interrupts. The 18 successful runs returned 42 after both
contexts retired. The other 12 stopped on the expected unauthorized reads.

The general K4 milestone remains open. This image exercises guest decisions
with scalar contexts. K3's protected frames and service are separate images.

## What ran

1. The supervisor programs a timer, marks the parent running and selects
   its entry. The parent checks an invalid WAIT, launches the child, tests
   duplicate launch and waits on the first lifecycle handle (slot 0,
   generation 0). A delayed WAIT also exercises an already exited child.
2. The child rejects an oversized allocation, obtains eight bytes, stores
   42, yields, reloads it and sends it to the parent. The guest rejects a
   second message to the full mailbox and a free at the wrong address.
3. The child frees its grant or exits with the allocation live. Guest exit
   code revokes any remaining grant and discards the saved register bank.
   A blocked parent becomes eligible when its WAIT returns (0, 37).
4. The parent checks that the handle was consumed. It receives (42, 1),
   then (0, 0) for an empty mailbox. It checks that a new allocation reads
   zero, writes 77 and exits with status 42. The guest retires the parent
   and halts. A successful halt requires no saved events or live grant.

### Source and compilation boundary

The [rebuild](../scripts/check-k4.py) uses the existing local Anka tree
at e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13 with local changes. It pins
os.rs and os/application_run.rs by content. The [source projection](../scripts/k4/project.py)
adapts the eight conditions in Process::is_schedulable to two live
process records and imports encode_wait_result and syscall constants.
The guest implements dispatch, alternate-first selection, allocation,
IPC, WAIT and teardown specifically for this board. Full Rust Kernel
methods and their hosted collections are still outside the compiler path.

An [independent test](../scripts/k4/oracle.rs) in a temporary copy of
Anka runs actual TRAP, Kernel::handle_syscall, finish_process and
wake_waiters. It checks the first handle, both WAIT orderings, rejection
of a second WAIT and the first two RECV results after ordinary SEND.
This caught an important distinction during review. Empty RECV reports
zero in both registers, while an invalid WAIT reports (u64::MAX, 0).
The oracle covers a subset of contracts. It does not supply decisions
or results during image replay.

The pinned rustc_codegen_cranelift compiles [guest Rust](evidence/k4/guest.rs)
to [scalar CLIF](evidence/k4/kernel.clif). The [restricted lowerer](../scripts/k3/lower.py)
emits Anka instructions through Asm64. The [caller programs and reference
board](../scripts/k4/k4.rs) use hand-written assembly. No host object files
enter the linker. This path still uses a CLIF dump and the scalar AOM
writer, separate from K2's direct protected backend.

### Linked image and hardware

Anka parses each AOM v6 module. Guest ankald selects each export in turn
and produces identical [system.bin](evidence/k4/system.bin) bytes.
All branches are local. There are no external call relocations.
The [disassembly](evidence/k4/system.asm) uses ROM base 0x4000.
The [manifest](K4.sha256) pins all nine files.

| Module | Image offset | Bytes |
| --- | ---: | ---: |
| [Supervisor](evidence/k4/kernel.aom) | 0 | 2408 |
| [Parent](evidence/k4/parent.aom) | 2408 | 412 |
| [Child](evidence/k4/child.aom) | 2820 | 256 |

The board supplies linked entry offsets, an initial timer setting and an
R8 test selector. TRAP saves the following PC. Timer delivery saves the
next unexecuted PC. Hardware keeps separate scalar register banks and flags.
The guest selects a fresh entry or a suspended context. ERET consumes
the selected event. User instruction fetch stays inside its module.

Supervisor words at 0x5000 expose current context and cause (0–1),
timer input (2), result (3), grant owner (4), timer reload (6), bank
selection (7), R0–R2 windows (8–10 and 12–14) and discard (15). The
guest owns process state (16–31), completion and mailbox data (32–34)
and compiler scratch. Hardware checks ownership of the word at 0x6000.
MCPUR uses separate domains, real Fabric grants and revocation, with a
test adapter to deliver register windows and select cores. [MCPUR2](../mcpur2/src/boot/entry/contexts.rs)
uses Fabric transactions and destroys and releases the allocation.
QEMU enforces a single grant and scrubs its backing word.

### Validation

Each row ran with timer periods 0 (disabled), 1, 2, 3, 5 and 7 user
instructions. A syscall takes precedence and dispatch restarts the slice.

| R8 | Scenario | Expected endpoint |
| ---: | --- | --- |
| 0 | Explicit free, then double free | Second free rejected, parent exits 42 |
| 1 | Exit while owning memory | Grant revoked, parent exits 42 |
| 2 | Load after free | Child denied |
| 3 | Delayed WAIT | Both timing orders observed, parent exits 42 |
| 4 | Parent reads while child owns the grant | Parent denied |

The [reference record](evidence/k4/reference.tsv) lists period, mode,
interrupt count, whether WAIT blocked, result and comma-separated image
offsets. Independent replays compare offsets and actual instruction words.
Both machines reject four separate mutations covering ERET without a
saved event, a cross-module jump and omission of each retirement command.
The QEMU standalone check inspects Ninja link inputs and symbols for the
Rust bridge. The hosted oracle runs only during the reference build.

From anka-cranelift with the sibling repositories and pinned toolchain, run

```sh
python3 -B scripts/check-k4.py
shasum -a 256 -c docs/K4.sha256
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --test k4
(cd ../anka-qemu && bash qemu/standalone.sh)
```

### Remaining K4 work

* Unify protected TRAP and ERET with these scalar banks. Carry pointer
  provenance, active frames, return stacks and generation-bound authority
  through timer switches. The simplified event window is a board contract.
* Replace two fixed banks, fixed addresses and prelinked launch with
  admitted process descriptors, reusable generation-checked handles and
  a configurable scheduler. Exercise multiple children and concurrent waiters.
* Port full SEND/RECV including sender identity, capability delivery and
  blocking. This mailbox holds one scalar and implements only R0 and R1
  of the receive result.
* Replace the one-word scalar allocation ABI with Anka's protected heap
  and asynchronous cleanup. Test concurrent users, outstanding operations
  and slot reuse. The denial cases currently stop the board at the fault.
* Compile the shared kernel methods directly through the protected backend
  and boot a combined system before claiming general kernel execution.

# Anka64 Rust target and std feasibility

The guest target is Anka64. Rust's platform abstraction implements OS
services. Instruction selection, the protected ABI, object emission and
linking have to work independently of that layer.

## What the current compiler accepts

Neither the installed stable 1.98.1 (48a229cea) nor the project's pinned
nightly 1.94.0 (e7d44143a) lists an Anka target. An explicit
`-Zcodegen-backend=cranelift --target anka64-unknown-none` invocation on
the nightly stopped at target specification lookup. That spelling is a
probe. The subsequent [RS01.2 compiler](RS01.md) accepts an explicit
JSON target for frontend work and builds Anka64 core metadata. Its
provisional layout does not settle protected pointer representation.

The [C03 probe](../scripts/check-c03.py) constructs specific Cranelift IR
and emits protected Anka64 AOM. All six AOM hashes matched the historical baseline. The linked sum returned 164 in all six link orders. The two [K2](../compiler/k2/) rustc hooks
recognize encode_wait_result and Process::is_schedulable by Rust identity
and validate their types. Neither accepts arbitrary std functions.
The [scalar supervisor](../kernel/k3/lower.py) expects one particular
entry signature and constant-offset accesses. A target JSON cannot
extend these paths to general Rust code.

The [HI02 inputs](evidence/hi02/resume-frames.json) produced the following
block counts through the [reader](../compiler/reader/main.rs) on patched
Wasmtime 0807b003. These are host CLIF diagnostics only. The full dump
had 9,638 filename length diagnostics. Both files for each selected
function were present and passed verification.

| Function | Before optimization | After optimization |
|---|---:|---:|
| native_control | 36 | 36 |
| validate_process_key | 14 | 13 |
| handle_async_interrupt | 21 | 21 |
| resume_from_trap | 9 | 9 |
| event_return | 52 | 52 |
| finish_process | 20 | 20 |
| reclaim_process | 44 | 44 |
| retire_all_pointer_frames | 52 | 52 |

No native HI02 kernel or Rust std image was produced. Host addresses
and offsets cannot stand in for protected references.

## Which parts of std to reuse

In the installed stable Rust sources under library/std/src/sys,
pal/xous/mod.rs imports unsupported/common.rs and supplies entry and
exit glue. This is a useful starting pattern for Anka userspace.
pal/motor/mod.rs calls moto_rt for startup, futexes and exit. Those
runtime dependencies would need Anka equivalents. Both ports select
additional implementations outside pal. The pinned nightly also includes Motor.
The [Motor cross-build](Motor-pal.md) exercises its stdout, exit and abort paths.
The [unsupported cross-build](Unsupported-pal.md) tests 21 fallback functions.

The same eight-byte write returned 8 through all three paths. Xous and
Motor emitted the same protected SYS_WRITE code and delivered the bytes
to UART. The fallback discarded them. Motor also preserved caller-supplied
exit codes, while the unsupported exit path always aborted. For Anka64,
select stdout and exit explicitly. Reserve the fallbacks for operations
the guest can tolerate losing, and test the observable result of each
service as it comes online. These probes use host std for type checking
and specialized guest calling conventions.

* Check alloc/mod.rs, thread_local/mod.rs and random/mod.rs separately.
  An allocator must preserve the lifetime and bounds of protected
  references. Single-thread storage is valid only with a single-thread
  execution contract. Unsupported randomness cannot provide entropy.
* For an initial guest, use the existing protected SYS_WRITE and SYS_EXIT
  paths. Validate an actual byte and the exit result. The unsupported
  stdio fallback can discard output. File, network and child-process
  operations can initially report unsupported if the guest avoids them.
  Unsupported time queries can panic.
* A cross-compiler runs on its build host. Its filesystem, environment,
  process and thread requirements do not need guest implementations
  to cross-compile a freestanding guest. Running rustc inside Anka is
  a separate self-hosting milestone.

The [RS01–RS08 proposal](Rust-native-roadmap.md) maps the guest service
dependencies and the longer-term goal of running rustc alongside AnkaCC.

## Next native check

Start with a small Rust function using core and a protected byte slice.
Carry the typed reference and length from rustc to the Anka64 calling
convention, emit AOM, link with ankald and check the same image on MCPUR,
MCPUR2 and standalone QEMU. Check an out-of-range length alongside the
successful write. Add alloc and userspace std after the target calling
convention, allocator and runtime have executable tests. Keep kernel
services in Anka to avoid making them depend on their own userspace PAL.

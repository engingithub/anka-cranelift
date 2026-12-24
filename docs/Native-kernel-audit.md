# MCPUR2.19 · Compiling the existing Anka kernel

**K2 has two protected kernel modules.** The private compiler
[emits and links the real wait-result encoder](K2-wait-result.md).
MCPUR, MCPUR2 and standalone QEMU execute the saved images for both
the encoder and [runnable predicate](K2-scheduler.md), reaching
[level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance). FPGA execution,
a general protected Rust target and separation of OS policy from emulation
remain open.

The [delivery plan](../mcpur2/os-boot-plan.md#native-kernel-delivery)
supersedes the standalone shell sequence. Keep the existing ROMs as
machine regressions. Measure progress by which Anka source functions
execute in the guest, which host dependencies disappear and which
services survive a cold boot on MCPUR2 and then anka-qemu.

## Existing Wasmtime code to reuse

[C03](C03-integration.md) already emits executable protected Anka64
code from constructed Cranelift IR. Reproduce the focused link and
execution checks from the repository root with
`CARGO_NET_OFFLINE=true python3 -B scripts/check-c03.py --aom --verify-port`.

The [runner](../scripts/check-c03.py) archives sibling Wasmtime at
`0807b003ef6250372b57cc083d2df28f8728abee` and applies the
[codegen patch](../backend/cranelift/codegen.patch) in a temporary tree.
It reuses the RISC-V backend's VCode machinery for Anka pseudo-instructions.
Anka encoding and [direct AOM emission](../backend/aom.rs) happen
in the probe. No RISC-V machine code enters ankald.

The K1 rerun reproduced all six module hashes. The AOM v6 main with
protected manifest v7 returned 73 through direct and linked execution.
The caller returned 74 in both link orders. The two-call sum returned
164 in all six orders with a live scalar spilled and reloaded. Stale
reads faulted and malformed metadata and invalid links were rejected.
This run covered the AOM checks only, using Anka's reference execution.

For K2, reuse C03's allocation, protected frame and relocation checks.
[Protected inputs](../backend/cranelift/protected.rs) and
[scalar callers](../backend/cranelift/caller.rs) currently construct their
own CLIF. Connect rustc-generated functions with target layout and
reference provenance to this path. Check compiler version compatibility
first. The separate MCPUR2.16 scalar translator does not use this path.

## Connecting rustc to the Anka64 ISA

**K2 integration design.** Build a private AOT backend from the pinned
rustc sources. The [C03 port](C03-integration.md#cranelift-01270-port)
now uses the same Cranelift release. Build the frontend and patched codegen
in one dependency graph so that both use the same Rust types.
Do not feed host objects or
optimized host IR to the production AOM emitter.

### Version and IR experiment

The installed x86-64 nightly's backend embeds Cranelift 0.127.0, matching
[its manifest](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/Cargo.toml#L11-L16).
The C03 probe and [reader](../compiler/reader/main.rs) now use
Wasmtime v40.0.0 with Cranelift 0.127.0 and regalloc2 0.13.3.
The earlier 0.140.0-dev reader rejected all 15 unoptimized inputs.
It stopped at `stack_store` in 14 cases and `imul_imm` in the write
closure. With the port, all 15 unoptimized and 15 optimized host
functions parse and pass verification. The reader now requires both
stages to succeed. These executions still use separate compiler builds.

The optimized dump comes after host code generation. Its host-specific
layout, scalarized addresses and System V signatures make it unsuitable
as an Anka64 ABI. This experiment checks textual compatibility only.

### Where to connect

1. **Target and module creation.** The pinned [ISA selection](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/src/lib.rs#L241-L350)
   parses a triple and looks up a registered backend. Define the Anka64
   target layout and calling convention, provide target ISA support and
   build a matching core sysroot. A custom JSON target alone cannot do
   this. C03 borrows RISC-V machinery internally. Its RISC-V ABI must
   never determine Rust object layout.
2. **Keep types before lowering.** Capture Rust argument and return
   layouts in [clif_sig_from_fn_abi](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/src/abi/mod.rs#L34-L48).
   Thread protected origins through [pointer operations](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/src/pointer.rs#L40-L126),
   copies, offsets, joins, calls and spills. Preserve these operations
   explicitly through optimization. Reject unsupported origins. A host
   `i64` or a `notrap` annotation conveys no Fabric authority.
3. **Consume the in-memory function.** Extend [CodegenedFunction and compile_fn](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/src/base.rs#L119-L201)
   to pass the finalized CLIF, symbol and protected contract into Anka
   lowering before ordinary host `module.define_function`. Verify the
   function and its Anka contract. Generalize C03's single-block
   admission and fixed int(void) caller to accept actual parameters,
   multiple blocks and results. Reuse VCode, register allocation and
   checked frame construction.
4. **Emit per codegen unit.** Adapt [make_module and emit_cgu](https://github.com/rust-lang/rust/blob/e7d44143a12a526488e4f0c0d7ea8e62a4fe9354/compiler/rustc_codegen_cranelift/src/driver/aot.rs#L325-L368)
   for AOM declarations, constants, imports, relocations and protected
   metadata. Send AOM directly to ankald. Account separately for rustc
   crate metadata and archive packaging. Retain the host path for host tools.

### First native function

The [first implementation](K2-wait-result.md) uses the actual
`encode_wait_result(&ProcessResult)` from Anka. Its eight
host blocks exercise reference loads, a discriminant, a guarded branch
table, an invalid-state trap and two scalar results. Derive target offsets
and discriminants from rustc. Check against the current files in
`~/git/cee/anka/src/anka64` as follows.

| Operation | Anka64 work to validate |
| --- | --- |
| Protected reference and field | Keep the pair indivisible. Use `PMOV` for copies, `PADD` for a checked field offset and `PREAD` for the scalar. Preserve pointer tags across `PSTORE` and `PLOAD` spills. Check operands and widths in `isa.rs`. |
| Variant selection | Lower validated cases to `CMP` and conditional branches. Preserve the invalid path without issuing a syscall for a compiler trap. Load the exit payload only on the exit path. |
| Result and linkage | Define the private Rust pair return convention. The AOM symbol in `aom.rs` has one return type tag. Keep the function internal initially and validate both values via a supported boundary. Do not misdeclare the pair as a scalar export. |
| Execution | Require agreement with Anka for all variants, including exits with 0 and the maximum code. Reject forged or stale references before reading. Validate on the reference CPU and MCPUR2. Leave syscall admission and ERET policy unchanged for this compiler test. |

## What compiled

Run from anka-cranelift on the audited Mac with the pinned nightly,
its Cranelift component, stable Rust for Wasmtime, the sibling Wasmtime
repository and cached Cargo dependencies including the reader lockfile.
The optional `--check-c03` mode fails on any parse or verification error
in a selected function at either stage. Omit the flag for the host inventory only.

```sh
python3 scripts/audit-native-kernel.py --anka ../anka --check-c03 > /tmp/anka-kernel-report.md &&
diff -u docs/Native-kernel-clif.md /tmp/anka-kernel-report.md
```

The [captured inventory](Native-kernel-clif.md) records the modified
Anka checkout, selected file hashes, compiler revision and host signatures.
The script builds the **whole library** with default features in a fresh
temporary Cargo target directory, locked and offline. It requests MIR,
object and the backend's CLIF dump with dev optimization and panic abort
on the library. It requires unique bodies and checks calls across dispatch,
write, wakeup and return. The host object contains the kernel methods.

Two builds agreed on the selected 15 bodies' signatures, block and direct
call counts. The compiler emitted 9,626 filename-length diagnostics during
the full IR dump. Long symbol names exceeded the filesystem limit.
This counts diagnostics, not distinct missing functions. All selected
bodies were present. The inventory cannot establish transitive coverage.
A complete audit needs a compiler-side symbol map with short filenames,
including generic instances, indirect calls, features and runtime imports.
The modified tree also means HEAD alone cannot reproduce this snapshot.

## Port ledger

Source locations below refer to Anka's `src/anka64/os.rs` at the captured
snapshot unless qualified. Every row still needs a guest implementation
or a verified hardware interface. The host implementation remains the
behavioral reference.

| Source | Preserve in native code | Replace or separate |
| --- | --- | --- |
| `hosted_boot.rs::run` (77), `Kernel::boot` (2136) | One successful boot, sealed image, nonempty code, checked extent, valid entry and delegated authority | Separate host signals, pipes and store access from installed boot. Obtain authoritative object information through hardware. Keep [Keycloak and installation checks](../mcpur2/os-boot-plan.md#boot-authority--required-for-an-installed-system) before session authority. |
| `Kernel` (1092), `Process`, `run_process_with_exit_stop` (2543) | Process identity, grants, budgets, saved context and fault policy | The hosted kernel owns a Fabric and each process holds an emulated core. Remove core stepping and optional dispatch callbacks from the guest. Save tagged registers, PC, SP and return state using the supervisor entry contract. |
| `classify_halt` (556), `handle_syscall` (2876), `resume_from_trap` (5710) | Distinguish faults, permitted calls and invalid requests. Read the frozen arguments and kinds. | Replace hosted HALT interception and `core.event_return` with vector entry, validated frame access and ERET. Preserve the protected dispatch allowlist. |
| `handle_protected_buffer_write` (3091) | Validate arguments, quota, pointer identity, span, heap ownership and all-or-nothing output | Replace direct Fabric calls with checked hardware accesses. Stage in guest storage. Reserve capacity before publishing to a guest-managed queue. |
| `run` (2286), `Process::is_schedulable` (178) | Drain completions, reevaluate receive and event waits, reap orphans, wake waiters and advance heap cleanup before selection | Replace the host round loop with supervisor scheduling, timer and completion interrupts. A pending completion must be processed before declaring the machine idle. |
| `validate_process_key` (1882), `handle_wait` (4047), `wake_waiters`, `finish_process` | Slot and generation checks, waiting on zombies, live IPC destinations, child results and teardown | Replace host process vectors and core writes with guest-owned tables and authorized frame updates. Protect against slot reuse while completion is pending. |

### External identity service

Anka's `src/anka64/keycloak_control/process.rs::worker` invokes
`scripts/keycloak/control.py` for the AC110 host lab. It administers a
disposable realm. Exclude that worker and its Python, Unix pipe and
process-group dependencies from native kernel requirements. Keycloak
runs externally. Preserve the client and trust requirements for
enrollment, current machine authorization at boot and separate user
sessions. An ordinary reboot requires no interactive Keycloak login.

### What the generated code revealed

- **Wait is the first compilation candidate.** `encode_wait_result` (229)
  has eight host blocks and zero direct calls. It takes a reference to
  `ProcessResult`, loads a discriminant, branches via `br_table` and
  returns two scalars. Compile the actual enum and function from Anka
  through a shared target-compatible module. Preserve the reference
  before CLIF erases it into a host `i64`. Derive layout from the target.
  Verify exit with the full 64-bit code, supervisor fault, protection
  fault and forced stop against Anka. Invalid handles use the separate
  `encode_wait_invalid` path.
- **The syscall ABI is a separate decision.** Lifecycle WAIT returns
  `(0, code)`, `(1, 0)`, `(2, 0)`, `(3, 0)` or `(u64::MAX, 0)` in
  R0 and R1. The current protected dispatch rejects WAIT. The MCPUR2
  [boot policy](../mcpur2/src/boot/entry/rom.rs) selects only R0.
  [ERET](../mcpur2/src/boot/entry/eret.rs) filters written lanes through
  that policy. Define the admitted lifecycle interface before enabling
  a second result. Check immediate and delayed wakeup, stale handles and
  preservation of R1 on unrelated calls. Never widen every trap's mask.
- **Scheduling requires target data layout.** The runnable predicate
  uses state equality, six absent wait conditions and a clear pause
  flag. The seven host calls include equality and Option checks.
  The [guest projection](K2-scheduler.md#guest-abi) now uses eight bytes,
  keeping the emulator core and host offsets out of guest memory.
- **The quota predicate is only one dependency.** The write wrapper has
  eight direct call sites. Its staging closure has 85, including
  `output_fits`, repeated `syscall_read_span`, `execute_read` and
  `read_heap_bytes`. Revalidate before copying, during the loop and
  after the last byte. A mid-copy revocation or allocation failure
  must leave visible output unchanged. UART output cannot be rolled back.

## Compiler and machine work still open

1. Pin a compatible rustc_codegen_cranelift source and target specification.
   Define protected references, slices, aggregates, multi-value returns,
   tagged spills, calls and relocations. The existing
   [scalar lowering](../examples/link_boot/output.rs) handles a constrained
   pattern. It cannot recover reference authority from a Mach-O file.
   Emit protected AOM directly and use ankald. Record the source hash,
   target layout, imports, exports and linked PCs for each compiled body.
2. Separate shared kernel policy from the hosted adapters in Anka.
   Inventory `core`, `alloc`, panic, compiler builtins, synchronization
   and device dependencies per reachable method. The library uses Vec
   and BTreeMap. A guest allocator, bounded failure behavior and a
   supervisor fault path are required. Audit remaining filesystem,
   network, IPC, session and driver paths before claiming completeness.
3. Boot the cross-built OS on MCPUR2. Require the real guest handler to
   service a protected write. Removing it must eliminate that service.
   Compare success, denial and interrupted execution with Anka.
4. On anka-qemu at `d4872d5`, the development path in
   `qemu/overlay/target/anka64/translate.c` calls `af_kernel_next`
   through the kernel helper. Boot the same hashed artifacts without
   that dispatch path or host syscall fallback. QEMU implements CPU,
   hardware Fabric and devices. The guest runs the OS and drivers.
   Apply the [bridge retirement test](Anka64-self-hosting.md#bridge-retirement-test).
   Guest rebuilding and FPGA validation remain separate acceptance steps.

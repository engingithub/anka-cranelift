# Compiling the Anka64 OS for hardware Fabric

For the full-library Cranelift build and native port order see the
[MCPUR2.19 audit](Native-kernel-audit.md).

This first audit covers the protected syscall path and representative Rust
system code. It starts [SH01 and R1](Anka64-self-hosting.md#delivery-sequence).
It does not close the full host-call inventory or establish a bootable target.

**First machine milestone:** run a protected user program that executes
`TRAP`, obtains a scalar result from a guest handler and resumes via `ERET`.
**First compiler milestone:** cross-compile Anka's `output_fits` from Rust
and use it as a decision inside that handler. These can proceed independently.
The same binary must eventually run on QEMU and FPGA with a matching machine
profile. The development bridge is useful only for comparison during bring-up.

## Where execution crosses into host code

Paths in this section are relative to `anka/src/anka64` unless qualified.

| Step | Current implementation | Standalone requirement |
|---|---|---|
| CPU execution | `anka-qemu/qemu/overlay/target/anka64/translate.c` has translators for MOVI, ADD, ADDI, CMP, B and HALT and calls development helpers including `gen_helper_anka_kernel`. | Implement architectural execution for every reachable instruction, including protected fetch and faults. No calls into a host scheduler or syscall dispatcher. |
| Trap entry | `core.rs`, `Sem::Trap` and `enter_event` save the return PC and protected image, clear live pointer kinds, enter supervisor mode, mask interrupts and select `trap_vector`. | Define reset authority, vector installation, executable supervisor mappings and a safe handler stack. Fetch the handler from the image. |
| Dispatch | `os.rs`, `classify_halt` interprets a supervisor HALT at the vector using the event cause. The host loop calls `handle_syscall` or a restricted compiler path. | Replace the HALT gate with guest instructions. Guest code selects the service, validates arguments and applies policy. |
| Return | `os.rs::resume_from_trap` invokes `core.rs::event_return` on behalf of a process. `Sem::Eret` uses that same primitive. | Execute ERET in supervisor code. Validate the saved context and restore only authorized results. |
| Blocking | `core.rs::native_syscall_identity` binds a suspended wait to a particular event. | Preserve that identity across guest scheduling and interrupts. Reject stale completions even if the process slot is reused. |

### The first missing contract

The [kernel entry Petri net](Kernel-entry.md) checks a proposed response to
failed supervisor fetch, unavailable resources and rejected returns.

The [SH02 CPU experiments](Kernel-authority.md#reference-audit) identify a
second constraint on the first guest handler. TRAP retains the caller's
domain and SP. Installing only a kernel domain permits a suitably mapped
ERET to execute, but the current saved-domain check rejects the return.
The machine needs to authenticate both domains before restoring the caller.

The descriptor table already has TRAP and ERET. **A handler that simply
writes R0 and executes ERET cannot return an arbitrary scalar in protected
mode.** The CPU restores the saved user image, then applies explicitly
registered syscall results. The reference test
`p107_event_encoded_trap_eret_restore_pointer_and_fault_without_pop`
demonstrates restoration after a handler overwrites R4. The legacy
`p6_trap_and_eret` round trip alone misses this constraint.

Today trusted Rust uses `protected_syscall_image` to inspect saved words and
pointer kinds, `write_syscall_result` to designate scalar results in R0–R12
and `commit_file_reference` for a narrowly authorized pointer result.
I found no general guest instruction in `desc.rs` that exposes these
operations. Ordinary register writes cannot substitute for them.

Specify the minimum privileged interface in Anka first. Define how a handler
reads the cause and authorized arguments, records a result for the current
event and returns. Preserve owner, domain, depth, frame and event checks.
Resolve how a compiled handler with its own protected frames accesses the
event, since the reference accessor rejects active pointer frames. Start
with scalars. Treat pointer arguments and pointer results separately.
Keep file-specific policy in guest code. Choose an encoding only after
checking existing privileged mechanisms and firmware options.

**Acceptance test.** Use a small test service with a result deliberately
different from its input. Run permitted and denied requests, then repeat
with a changed guest policy and unchanged CPU implementation. Check the
handler PC, return PC, privilege, flags, pointer kinds and untouched lanes.
An interrupt must never export scratch values. Reject a bad frame without
popping it. Run first against the Anka model, then on QEMU built without
the bridge. Compare the same image on FPGA when available.

## Fabric and runtime ownership

Fabric is hardware. This audit samples the Rust reference model because
it contains both hardware behavior and policy used by the hosted OS.
Only OS policy, runtime code and the kernel interface to hardware belong
in the guest build. Emulator checks and implementation details of the
FPGA stay outside the Anka64 software toolchain.

| Source evidence | Compile into the guest | CPU, devices or reference model |
|---|---|---|
| `fabric.rs`, `try_alloc_object`, `grant`, `derive_from_authority_id`, `revoke` | Choose allocations, domains, grants, lifetimes, budgets and revocations. | Specify protected state updates, initial authority and enforcement on every access. A writable guest record alone cannot confer authority. |
| `state.rs::Capability64::covers`, `fabric.rs::validate`, `phase_authorize`, `validate_precommit`, `phase_commit` | Reuse range and permission logic for policy and diagnostics. | Enforce object identity, bounds, generation and commit ordering even for hostile code. Test revocation between authorization and commit. `covers` alone omits generation. |
| `os.rs` process loop, `core.rs`, `scoped_pointers` | Compile scheduler, context selection, loader, admission and drivers. | Replace calls to `core.step` with actual CPU execution. Protect context switches, pointer tags, frame ownership and exceptional return. Keep the emulator as an external oracle. |
| `os/guest_directories/adapters.rs`, `os/locales/policy.rs`, `os/compiler_retry/storage_profile.rs` | Load bounded policy from guest configuration or boot data. Preserve validation and failure behavior. | Remove host environment and filesystem lookups from boot and service paths. Expose storage through device interfaces. |
| `fabric/compiler_trace.rs` and `state/read_payload.rs` | Budget guest-owned buffers and handle allocation failure. | Separate model trace storage and host diagnostics from architectural state. Port only the accounting needed by the guest. |

The current crate also builds host tools and other CPU models. Extract a
shared Rust source boundary for the kernel and its drivers. Start with
`core` and panic-abort, provide compiler builtins, then add a bootstrap
allocator and `alloc`. Audit `Vec`, `String`, `BTreeMap`, `Arc` and fallible
reservation paths before enabling them. Define allocation failure, stack
limits and fault handling before relying on them during boot.

`os/typed_socket.rs` uses `AtomicU64::fetch_update` for socket epochs.
`os/typed_socket/select.rs` uses `Arc<Mutex<dyn ServerVerifier + Send>>`.
`core.rs` also generates context identities in the model. Classify which
identities and locks survive the split. The 57-entry ISA table describes
atomic XCHG. Exchange alone does not establish Rust compare-exchange or
ordering semantics. Specify supported atomic widths, synchronization,
interrupt reentrancy and any runtime helpers before advertising them to
rustc. Test concurrent issuance, exhaustion and interrupted lock holders.

## Compiler evidence and next steps

The current C03 probe constructs CLIF. `backend/cranelift/anka.rs` and
`protected.rs` use a RISC-V backend for allocation experiments.
`backend/plan.rs` accepts two fixture layouts with one to three spill cells.
`backend/aom.rs` demonstrates direct AOM for selected modules.
These are useful tests to retain while building a registered target.

The following instructions were observed in real host Cranelift output
before optimization. Host calling conventions and layouts are provisional
evidence only.

| Real Rust input | Observed work | Next proof on Anka64 |
|---|---|---|
| `os/application_run.rs::output_fits` | Two 64-bit inputs on the Mac, unsigned comparisons, constants, conditional branches, subtraction and boolean return. | Define target data layout and scalar ABI. Compile the original function through rustc to direct AOM, link with ankald, call from a C fixture and compare boundary cases. Inspect branch targets and omit redundant NOPs. |
| `state.rs::Capability64::covers` | Loads through a borrow, calls, stack addresses, spills, branches and subtraction. | Preserve pointer identity before lowering references to plain integers. Verify protected argument passing, frame metadata, reloads, lifetime faults and overflow-safe bounds. |
| `fabric/compiler_trace.rs::CompilerTraceConfig::storage_charge` | Checked size calculations, calls, stack operations, branch tables, narrowing and trap paths. | Check target record sizes, checked arithmetic and Option results. Never serialize the host Rust layout as a guest ABI. |
| Broader OS and hardware-model audit sample | Indirect calls, symbol addresses, memory operations, extension, shifts, unsigned division and remainder, atomic operations. | Add data and function relocations, aggregate ABI, protected indirect calls and runtime helpers. Reject unsupported operations explicitly. |

Pin compatible rustc, rustc_codegen_cranelift and Cranelift revisions.
Decide how Rust references, raw pointers, slices and function pointers
retain authority through MIR, CLIF, allocation and AOM. Verify CC_A
register clobbers across calls. Keep AOM v6 and protected frame manifest
v7 distinct. The first scalar proof leaves these pointer obligations open.

## Evidence and reproduction

Snapshot: `anka-cranelift` bdcc6cb, `anka` 3aebc72 with local FM150
file-metadata edits, `anka-qemu` d4872d5. The working tree matters.
The host library dependency file listed 222 Rust files under `src/anka64`,
including 62 OS and 21 Fabric files. These are build inputs, not a guest
dependency closure. The CLIF dump omitted functions whose filenames
exceeded filesystem limits. The instruction list is a sample.

Run from `anka-cranelift` with sibling checkouts.

```sh
python3 -B scripts/check-system-rust.py
python3 -B scripts/check-system-rust.py --target wasm32-unknown-unknown
```

The probe compiles the actual OS predicate with a small C ABI wrapper as
a core-only object. It also builds a `no_std` library using `alloc` from
the state module, its read payload submodule, the predicate and the trace
configuration. Temporary copies substitute core paths and import alloc
types. The native driver checks bounds, permission masks, object identity
and trace charges. The WebAssembly control requires its installed Rust
target and only compiles. Neither control boots a system.

For the host Cranelift check, set `RUSTUP_TOOLCHAIN` to a nightly and
`CG_CLIF_BACKEND` to its matching backend library path. The audited host
was aarch64-apple-darwin, rustc 1.97.0-nightly (7c3c88f42). Its backend
is separate from the C03 Wasmtime checkout. Run the probe again with those
variables exported. To reproduce the host library and selected tests, use
a fresh target directory.

```sh
cd ../anka
out=$(mktemp -d)
cargo rustc --lib --locked --target-dir "$out/lib" -- \
  -Zcodegen-backend="$CG_CLIF_BACKEND" -Cpanic=abort
cargo rustc --lib --locked --profile test --target-dir "$out/test" -- \
  -Zcodegen-backend="$CG_CLIF_BACKEND"
"$out"/test/debug/deps/anka-???????????????? --test-threads=1 \
  anka64::core:: anka64::state:: anka64::fabric:: \
  anka64::os::tests::typed_socket_tests::s1_socket_ \
  anka64::os::tests::p92b_send_key_ anka64::os::tests::p92e4_ \
  anka64::os::native_events:: anka64::os::application_run:: \
  anka64::os::guest_directories::tests::fm150_ anka64::os::stdio:: \
  anka64::os::guest_files::tests::tc145_
```

The host library compiled. Across the CPU and system selections 458 tests
passed and one protected C callback test needed a separate runner fixture.
The Mac linker warned about missing platform load commands and assumed
macOS. No Anka64 rustc target or guest Rust binary was produced.

**Separate development issue.** The sync run passed both loader suites
but stopped at `anka-qemu/bridge/src/kernel.rs` because the child-result
match omits `ProcessResult::Forced`. If using the bridge for regressions,
propagate that outcome through the Rust and C status interfaces and test
it separately. This does not gate the standalone architecture. Do not
treat a previous sync stamp as evidence for the current tree.

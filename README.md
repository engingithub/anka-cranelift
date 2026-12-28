# Anka Cranelift

**Current research · [HI02 hardware, firmware and native kernel responsibilities](docs/HI02.md)**

GNU nano remains the immediate milestone in Anka. The [HI01 inventory](docs/HI01.md) traces
hosted kernel access to MCPUR and Fabric under two build profiles.
The [shared plan](mcpur2/os-boot-plan.md#hardware-interface-completeness)
keeps native reachability separate from Rust API reuse. K4L.3c awaits the architectural decisions in Anka.

**MCPUR2.19 research checkpoint** — [K4L.3b scalar machine resources](docs/K4L.3b-resources.md)
exercises guest-created domains, mappings and contexts on MCPUR2 and
standalone QEMU. Protected integration and native SPAWN and WAIT remain open.

The [MCPUR2 reuse audit](docs/MCPUR2-reuse-audit.md) demonstrates protected
execution on Anka's existing CPU and shared Fabric. It identifies the
supervisor interface and layout gaps before K4L.3c.

[K4L.3a hosted reference](docs/K4L.3a-hosted.md) records two concurrent
children, collection, reuse and deferred cleanup in the existing Anka kernel.

[K4L.2 guest-controlled launch](docs/K4L.2-launch.md) checks two successive
protected contexts on MCPUR2 and standalone QEMU.

[K4L.1 hosted launch reference](docs/K4L.1-reference.md)
reproduces two successful schedules and eight denial or fault cases.

The [process launch and delegation audit](docs/K4L-launch-audit.md)
documents the existing Anka supervisor, authority checks and proposed native port.

[Blocking protected syscalls](docs/K4B.md)
passed level 5 for two pre-admitted jobs. The guest rechecks receive
authority before completing a wait across context switches.

[Protected preemption](docs/K4P-protected-switches.md)
passed level 5 with two live frames per job, distinct return PCs and
a timer interrupt at every non-TRAP user instruction.

[K4 process and memory management](docs/K4-processes.md)
passed level 5 for two scalar contexts, timer preemption, WAIT, IPC and
one revocable allocation. General protected process switching remains open.

[K3 kernel entry, TRAP and protected write](docs/K3-service.md)
passed level 5 for the eight-byte service profile. The full kernel port remains open.

[The runnable predicate](docs/K2-scheduler.md) and
[wait-result encoder](docs/K2-wait-result.md) run on MCPUR, MCPUR2 and bridge-free QEMU.
Follow the [Rust kernel audit](docs/Native-kernel-audit.md) and
[delivery plan for MCPUR2 and QEMU](mcpur2/os-boot-plan.md#native-kernel-delivery).

## Objective

**We should reuse the existing OS logic throughout this effort.** Compile
the current Anka kernel and services from `~/git/cee/anka`. Keep process
creation, scheduling, WAIT, delegation and cleanup decisions in guest
software. When a host dependency blocks compilation, isolate that dependency
and verify the port against the original code. Record any divergence.
MCPUR2 and QEMU implement the hardware operations the kernel needs.

Build a Cranelift backend that compiles **Anka64's own Rust operating system**
and its drivers to protected Anka64 machine code. Bootstrap with
host rustc and rustc_codegen_cranelift, emit AOM directly, link with ankald
and boot the same system image on QEMU and an FPGA implementing the same
machine profile.

On QEMU the user should boot once, sign in, and launch applications by
typing commands in a guest terminal. The guest shell, kernel and services
resolve programs, check authority and return to the prompt. See the
[interactive QEMU acceptance scenario](docs/Interactive-QEMU.md).

## Repository layout

| Directory | Responsibility |
| --- | --- |
| [backend](backend/) | Anka64 code generation, protected register operations, encoding, AOM emission and the private Cranelift patch |
| [compiler](compiler/) | rustc_codegen_cranelift hooks, K2 lowering and the CLIF compatibility reader |
| [kernel](kernel/) | Native kernel projections, restricted supervisor lowering and their reference comparisons. The full Rust OS source stays in Anka. |
| [mcpur2](mcpur2/) | Independent CPU, hardware Fabric and device emulator |
| [verification/reference](verification/reference/) | Hosted MCPUR comparisons, C03 probe and K4L launch evidence capture |
| [verification/regalloc](verification/regalloc/) | Allocator replay and exhaustive register pressure checks |
| [verification/protection](verification/protection/) | Fault, protected admission and frame retirement checks |
| [scripts](scripts/) | Build, synchronization and verification commands |
| [tests](tests/), [examples](examples/), [theories](theories/) | Integration tests, executable examples and formal models |

The root Cargo binary starts in [verification/main.rs](verification/main.rs).
It exercises the backend. Build MCPUR2 independently with
`cargo build --manifest-path mcpur2/Cargo.toml --locked`. The C03 driver
assembles the same backend and verification modules in a temporary workspace.

## How we track Anka

**`~/git/cee/anka` is the authoritative source for Anka64.** Its working
tree defines the ISA, ABI, AOM and Fabric semantics and supplies the Rust
OS, AnkaCC, libraries and userspace tools. Work on GNU nano there drives
improvements to the compiler, runtime and OS services. Native kernel
development proceeds in parallel and incorporates those improvements as
they become available.

| Repository | Responsibility |
| --- | --- |
| `anka` | Develop the OS, AnkaCC and userspace in the hosted environment. Supply current sources and reference behavior. |
| `wasmtime` | Supply Cranelift. Our [C03 integration](scripts/check-c03.py) applies the Anka changes to a temporary copy. |
| `anka-cranelift` | Cross-compile the upstream Rust kernel and drivers, integrate updated AnkaCC and userspace tools, and boot the resulting system on MCPUR2. |
| `anka-qemu` | Implement the same machine contract and boot the same native image with the host kernel bridge disabled. |

**Do not change `~/git/cee/anka` unless the user explicitly asks you to.**
Use the files currently in that directory, including uncommitted edits
and new source files. Do not substitute a fresh clone or a copy of HEAD.

From `anka-cranelift`, run
`python3 -B scripts/sync_anka.py --status` to check for drift, including
uncommitted changes. Follow the [synchronization guide](docs/sync-anka.md)
to rebuild and verify affected consumers against the same upstream inputs.
Check updated tools and services on the native path as they become usable.
If a fix belongs in Anka, document the issue and proposed upstream change.
Keep integration changes and generated artifacts in the consuming projects
or an isolated build directory.

## Native execution and self-hosting

**Fabric is hardware.** MCPUR2 and QEMU emulate the CPU, Fabric and
devices. The FPGA implements them in logic. The kernel requests operations
through the architectural interface. Fabric enforces object identity,
bounds, permissions, generations and transaction ordering even for
supervisor requests. The guest build produces no Fabric binary.

Applications execute `TRAP` to
enter the guest kernel. The kernel runs native Anka64 code and returns via
`ERET`. The [standalone machine](docs/Anka64-self-hosting.md#system-calls-without-a-host-bridge)
must boot and run with the development execution bridge removed.

Self-hosting means the running guest can rebuild its Rust kernel,
drivers and userspace from source, install the results, reboot
and repeat without host build services. Rebuilding rustc itself is a further
bootstrap test. See the [system acceptance criteria](docs/Anka64-self-hosting.md#what-counts-as-self-hosting).

The [Rust roadmap](docs/Rust-native-roadmap.md) tracks the path to guest
rustc. [RS03.1](docs/RS03.1.md) starts general Anka64 code generation
with multi-function Rust crates. Standard library types such as `Box`
and `Vec` serve as acceptance tests for the same backend.
[AT09](docs/AT09.md) covers the PAT1 guest target, Rust atomics and the
linked `Arc<usize>` lifecycle.

See the [MCPUR2 OS boot plan](mcpur2/os-boot-plan.md) for the route from
linked guest fixtures to a self-hosted system.

The [C03 port to Cranelift 0.127.0](docs/C03-integration.md#cranelift-01270-port)
matches the pinned Rust frontend version. Run
`python3 -B scripts/check-c03.py --aom --verify-port` to verify all six
protected modules against the original bytes.

The prototype tests protected register allocation, execution and linking.
[MCPUR2.16](mcpur2/integrated.md) boots a guest assembly kernel that calls
one Rust OS policy compiled from rustc-generated Cranelift IR. The full
Anka OS still runs as host Rust in the reference system.
The CC2 fixed point verifies the C compiler portion of the bootstrap.

See the [Rust system audit](docs/Rust-system-audit.md) for the protected
syscall path, compiler gaps and a repeatable probe of real Anka sources.
The [SH02 kernel authority findings](docs/Kernel-authority.md) explain why
TRAP entry and ERET must change together and which failure paths remain open.
The [SH03 entry model](docs/Trap-entry.md) follows a trap through the first
supervisor stack write and illustrates the fault paths in the Kleis editor.
The [SH04 return model](docs/Trap-return.md) checks when ERET can safely
restore the caller and shows what happens if authority changes mid-return.

The [development methodology](docs/Self-hosting-methodology.md) separates
reference tests from evidence of independent guest execution.

[MCPUR-2](mcpur2/README.md) is the experimental standalone CPU project.
Its [first standalone run](mcpur2/cpu-smoke.md) executes three Anka64 instructions through Fabric.
The [first audit](mcpur2/audit.md) identifies the hardware and guest responsibilities.

## Working with the evolving Anka tree

Run `python3 -B scripts/sync_anka.py` to rebuild and test both consumers of the sibling Anka working tree. Use `--watch` for automatic checks while editing, `--status` for a freshness check and `--full` for the exhaustive sweep and guest compiler fixed point. See the [synchronization guide](docs/sync-anka.md).

The [Anka64 platform roadmap](docs/Anka64-self-hosting.md) describes the hardware boundary and the path from today's compiler fixed point to disk boot, a guest-built operating system and guest Rust.

## Milestones

**[C03.15 — CC2 fixed point under QEMU](docs/C03-integration.md#c0315--cc2-fixed-point-under-qemu)** rebuilt the Anka C compiler twice. Both AOMs and linked images matched each other and the independent reference. A new application compiled by the rebuilt compiler exited with 42. The next C bootstrap goal is [guest-controlled compilation and execution](docs/C03-self-hosting.md#c0316--put-the-build-under-guest-control).

**[C03.14 — Reproducible QEMU integration](docs/C03-integration.md#c0314--reproducible-qemu-integration)** runs all six module orders with the regular sibling QEMU build. The native tests cover 57 descriptors and ten linked applications, including TC144 callbacks and variadic arguments. The independent host probe remains available for comparison.

**[C03.13 — Scalar spill across calls](docs/C03-integration.md#c0313--scalar-spill-across-calls)** keeps 73 live across a second imported call returning 91. All six module orders return 164 in the reference machine and in a separate Anka64 QEMU development run. Generate the three modules with `python3 scripts/check-c03.py --aom`. With a compatible QEMU bridge and guest linker, run `python3 scripts/check-c03-qemu.py`.

The [C03.14–C03.16 plan](docs/C03-self-hosting.md) targets self-hosted Anka64 under QEMU, followed by a guest `rustc` running on Anka64. The current host probe constructs CLIF directly and emits protected AOM. Guest execution now covers the resulting application. The Cranelift fixtures compile on the host. The CC2 guest compiler follows a separate bootstrap path.

**[C03.12 — Scalar caller from CLIF](docs/C03-integration.md#c0312--scalar-caller-from-clif)** lowers both sides of a protected cross-module call from verified CLIF. The caller imports `int read_abba(void)`, calls it and adds one. Run `python3 scripts/check-c03.py --aom` to verify both link orders and save `target/c03.12/caller.aom` and `target/c03.12/callee.aom`. Omit `--aom` for the full sweep. The fixtures construct CLIF directly. Rust frontend integration remains open.

**[C03.11 — Cross-module calls](docs/C03-integration.md#c0311--cross-module-calls)** established the Asm64 reference caller and Cranelift ABBA callee. The probe retains the reference for byte comparison and a separate stale-pointer control.

**[C03.10 — Protected AOM link](docs/C03-integration.md#c0310--protected-aom-link)** emits an AOM v6 module with a v7 protected frame manifest directly from an allocated Cranelift fixture. Run `python3 scripts/check-c03.py --aom` to link it with the real userspace `ankald`, verify execution against direct boot and save `target/c03.10/main.aom`. Omit `--aom` to include the exhaustive sweep. The input is constructed CLIF. Rust frontend integration remains open.

**[C03.9 — Exhaustive short read coverage](docs/C03-integration.md#c039--exhaustive-short-read-coverage)** checks all 31 short read orders against all 3,969 feasible register constraints. Run `python3 scripts/check-c03.py` to verify every input on two layouts and four data profiles. Equivalent schedules share guest execution after their allocations, edit timing and emitted bytes agree.

**[C03.8 — Short read sequences](docs/C03-integration.md#c038--short-read-sequences)** covers all 31 A/B orders of length zero through four across eight register constraints. C03.9 includes these cases in the exhaustive sweep. Replay now omits a redundant PMOV when both register pairs already hold the same live value.

**[C03.7 — Intermediate read faults](docs/C03-integration.md#c037--intermediate-read-faults)** checks that the direct and allocated guests fault at exactly the selected read without changing registers, pointer tags, frame depth or stack bytes during the fault. Run `cargo run --locked -- --reads ABBA` to exercise both consecutive B reads independently.

**[C03.6 — Ordered read effects](docs/C03-integration.md#c036--ordered-read-effects)** checks the effects derived from verified CLIF against the operations decoded from finalized VCode. Try `cargo run --locked -- --reads BABA` and `cargo run --locked -- --reads ABBA`. The exhaustive sweep includes all four original orders.

**[C03.5 — Typed guest operations](docs/C03-integration.md#c035--typed-guest-operations)** decodes the finalized VCode stream for two programs. The longer one reads B before defining C. Run `cargo run --locked -- --early-b` for the standalone swap demo or `python3 scripts/check-c03.py` for the full Cranelift comparison. Both ordinary guest paths reject NOPs.

**[C03.4 — Data operands from CLIF to Anka64](docs/C03-integration.md#c034--data-operands-from-clif-to-anka64)** carries each local index, cursor and byte through Cranelift VCode into the guest. The original sweep covers 31,752 comparisons, including equal-cursor local permutations.

**[C03.3 — Protected CLIF lowering](docs/C03-integration.md#c033--protected-clif-lowering)** starts from a verified, single-block Cranelift IR function. The isolated probe checks pointer origins and operation order, lowers to Anka pseudos and executes both layouts. Run `python3 scripts/check-c03.py` to print the CLIF and repeat the sweep.

**[C03.2 — Cranelift VCode probe](docs/C03-integration.md#c032--cranelift-vcode-probe)** compares real VCode allocations with the standalone fixture. All 3,969 feasible inputs matched, and all 7,938 Anka64 comparisons passed. Run the isolated test separately from Cargo's standard suite.

```bash
python3 scripts/check-c03.py
```

**[C03.1 — Cranelift integration architecture](docs/C03-integration.md)** identifies the pre-emission audit point. Replay and lowering now consume the regalloc2 function interface used by VCode. All 51 tests passed with the standalone fixture.

**[C02.10 — Generated differential tests](docs/C02-allocator.md#c0210--generated-differential-tests)** checks every feasible register constraint combination for the six-instruction fixture. All 7,938 comparisons passed across 120 distinct schedules. The sweep exposed a third protected cell used by 108 inputs.

```bash
cargo run --locked --release -- --sweep
cargo run --locked -- --case 00060806
```

**[C02.9 — Protected register swap](docs/C02-allocator.md#c029--protected-register-swap)** uses a second typed spill cell to exchange B and C while A remains spilled. Run `cargo run --locked` for all four schedules in both layouts. All 46 tests passed in debug and release.

**[C02.8 — Value identity and liveness](docs/C02-allocator.md#c028--value-identity-and-liveness)** replaces the schedule whitelist with per-value use counts and copy tracking. Run `cargo run --locked` for the default, moving B and moving C schedules. All 42 tests passed in debug and release.

**[C02.7 — Moving B under pressure](docs/C02-allocator.md#c027--moving-b-under-pressure)** accepts the four-edit schedule that C02.1 rejected. Run `cargo run --locked` to compare the original 20-byte sequence and the 24-byte sequence in both layouts. All 35 tests passed in debug and release.

**[C02.6 — Frame retirement on Anka64](docs/C02-allocator.md#c026--frame-retirement-on-anka64)** executes the allocated guest as a callee. After PUNFRAME and RET, stale reads and reloads fault even when the same stack addresses are reused. Fresh controls read 91. All 31 tests passed in debug and release.

**[C02.5 — Independent handles at equal cursors](docs/C02-allocator.md#c025--independent-handles-at-equal-cursors)** runs both the [shared-local guest](docs/C02-allocator.md#c024--protected-guest-execution) and a guest with three distinct descriptors at cursor 3. Both use the same 20 bytes of allocator edits. Direct and allocated guests read 42 through A and 73 through C. The tests also detect swapped pointers after both reads succeed. The suite includes a [frame-loader comparison](docs/C02-allocator.md#frame-loader-regression).

Cargo uses the sibling `../anka` library with `qemu-frames` for tag and depth observations. Run the tests and the comparison from this project root.

```bash
cargo test --locked
cargo run --locked
```

**[C01 — Protected register allocation prototype](docs/C01-prototype.md)** passed its [C01.10 acceptance review](docs/C01-prototype.md#c0110--acceptance-and-handoff). The Kleis checks cover a supplied schedule inside one stable frame. C02.1 checks allocator edits against that schedule.

Run all ten local suites, their negative cases and two temporary mutations from the project root with Kleis 1.0.0 and sibling Anka and Kleis checkouts.

```bash
python3 scripts/check-c01.py
```

- [Allocation policy](theories/allocation_policy.kleis) imports Anka’s pair validity rule and proves that exactly R6 and R8 are eligible starts.
- [False witnesses](theories/allocation_policy_false_witnesses.kleis) test R4, R7, R9 and R10.

C01.2 checks two distinct pointer values at one program point. [Live-pair compatibility](theories/live_pairs.kleis) uses Anka’s tag invalidation rule to verify that writing either lane of one live pair leaves the other pair’s tag intact. [False witnesses](theories/live_pairs_false_witnesses.kleis) exercise conflicts and scratch exclusion.

C01.3 proves [the two-pair capacity bound](theories/register_pressure.kleis). Three live values require at least one outside registers. [False witnesses](theories/register_pressure_false_witnesses.kleis) cover pair collisions and scratch borrowing.

C01.4 checks [protected spill slot eligibility](theories/spill_slot.kleis) against a trusted local declaration in an admitted frame. [False witnesses](theories/spill_slot_false_witnesses.kleis) exercise geometry, slot type, ownership, generation and lifetime.

C01.5 models [PSTORE into the eligible local](theories/pstore.kleis). A committed store preserves the captured pointer words and kind. Rejection leaves the old cell intact. [False witnesses](theories/pstore_false_witnesses.kleis) cover authentication, destination identity, transaction checks and premature effects.

C01.6 [reloads the committed spill](theories/pload.kleis) and checks the protected binding, current descriptor and read authority before installing the destination pair. [False witnesses](theories/pload_false_witnesses.kleis) cover corruption, stale authority, invalid destinations and null handling.

C01.7 compares [direct and reloaded byte reads](theories/pread.kleis). Both paths return 42 at offset 3 and reject one-past or revoked access without changing R12. [False witnesses](theories/pread_false_witnesses.kleis) check the read guards and rejection effects.

C01.8 [moves, spills and reloads a pointer under register pressure](theories/pmov.kleis). Both pairs are reused before the reload. The other live temporary survives. [False witnesses](theories/pmov_false_witnesses.kleis) exercise invalid moves and unsafe reuse.

C01.9 [retires the owning frame](theories/punframe.kleis). Neither the restored register pair nor the spill can recover authority after exit. [False witnesses](theories/punframe_false_witnesses.kleis) cover invalid exits, stale access and epoch reuse.

C01.10 [checks scalar exclusion, protected raw addressing and fault order](theories/acceptance.kleis). The [false witnesses](theories/acceptance_false_witnesses.kleis) include a move that faults before an observable write.

To run individual suites manually, use

```bash
export KLEIS_ROOT="$PWD/../kleis"
kleis test theories/allocation_policy.kleis
kleis test theories/live_pairs.kleis
kleis test theories/register_pressure.kleis
kleis test theories/spill_slot.kleis
kleis test theories/pstore.kleis
kleis test theories/pload.kleis
kleis test theories/pread.kleis
kleis test theories/pmov.kleis
kleis test theories/punframe.kleis
kleis test theories/acceptance.kleis
kleis test theories/allocation_policy_false_witnesses.kleis
kleis test theories/live_pairs_false_witnesses.kleis
kleis test theories/register_pressure_false_witnesses.kleis
kleis test theories/spill_slot_false_witnesses.kleis
kleis test theories/pstore_false_witnesses.kleis
kleis test theories/pload_false_witnesses.kleis
kleis test theories/pread_false_witnesses.kleis
kleis test theories/pmov_false_witnesses.kleis
kleis test theories/punframe_false_witnesses.kleis
kleis test theories/acceptance_false_witnesses.kleis
```

Expect 3, 4, 3, 5, 7, 7, 8, 7, 6 and 4 passing examples. Run the ten false-witness commands individually. Each intentionally exits with status 1. Expect 4, 4, 5, 14, 16, 18, 10, 10, 13 and 3 explicit Z3 disproofs respectively. A parser error or solver timeout is a failed check.

Anka owns the architecture and ABI. Wasmtime owns Cranelift. Follow the [Anka source policy](#how-we-track-anka) and leave the Wasmtime source tree unchanged. Put prototype code, theories, test inputs and generated outputs in this project.

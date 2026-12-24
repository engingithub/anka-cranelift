# MCPUR-2 · Standalone Anka64 development

MCPUR is the Rust CPU emulator in Anka. MCPUR-2 is the experimental
machine in this repository. The linked ROMs now exercise guest syscall policy and
two isolated processes. The [console ROM](console.md) prints from reset
and a timer handler. The [compiled ROM](nested.md) executes AnkaCC2
output during reset, user execution and trap service. The
[development handoff](handoff.md) starts a minimal init program.
The [Fabric ROM](guest-fabric.md) exercises guest allocation and a tagged
pointer spill across a syscall. Two [guest schedulers](guest-schedule.md)
run init through a child fault and a successful second wait. The
[integrated boot](integrated.md) calls Anka’s compiled Rust output policy. The
[active roadmap](os-boot-plan.md#native-kernel-delivery) starts with Anka’s
existing Rust kernel and requires the same native image to boot on QEMU.

## Boot the linked kernel

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline -- --rom mcpur2/evidence/boot.rom
```

The [linked boot report](linked-boot.md) covers guest-controlled user
entry, the experimental launch device and rebuilding the ROM with ankald.

## Reuse before K4L.3c

The [reuse audit](../docs/MCPUR2-reuse-audit.md) tested Anka's existing
CPU and Fabric outside this standalone crate. Preserve the board and its
independent regressions. Use Anka's existing protected context machinery
for the proposed Rust integration. The standalone executable is unchanged.

## Parallel development

- **Anka** continues developing Nano, grep, libraries, the compiler and
  hosted services. Its working tree remains the reference for compatibility.
  Standalone boot is independent of application acceptance.
- **Anka Cranelift** owns the experimental machine changes, Kleis models,
  guest fixtures and comparisons. Start with hand-assembled code where
  necessary and repeat with compiler output as it becomes available.
- **Anka QEMU and FPGA** eventually execute the same images independently.
  MCPUR-2 evidence alone cannot satisfy the [L4 or L5 requirements](../docs/Self-hosting-methodology.md).

## Machine boundary

Build MCPUR-2 as an independent host-native Rust crate under `mcpur2/`,
with its own Cargo manifest, lockfile, executable and hardware tests.
The emulator runs on the developer's CPU. Anka64 instructions are the
input it executes. Hand-assembled fixtures can exercise the hardware
before Cranelift can compile a kernel.

The emulator owns CPU state, physical memory, hardware Fabric checks,
interrupts and device models. Guest firmware establishes boot resources.
Guest code implements scheduling, syscall policy, resource management and
drivers. Fabric is hardware and independently enforces each request. The same guest image should eventually run on QEMU and FPGA.

Keep the root project's existing Anka dependency for reference probes.
MCPUR-2 must build and test without a sibling checkout, the Anka crate,
the hosted OS, application tests or the Cranelift backend. Review the
dependencies and license of each upstream component before reuse.
Record the origin and content hash of reused sources. Keep reference
comparisons separate from the standalone build.

The [Hardware Fabric literature survey](hardware-fabric-survey.md) compares
object addressing, revocation and DMA implementations and proposes tests
for changes of authority or placement during a transfer.

See the [placement results and investigation queue](placement-investigation.md)
for the first reference discrepancy and proposed commitment rule.

The [device investigation](device-placement.md) distinguishes an explicit
Fabric move from normal allocation and fresh-object reuse.

The [compaction study](compaction.md) compares operating systems and
measures how fragmented layouts and pins affect contiguous allocations.

## First CPU run · MCPUR2.02

Run `cargo run --manifest-path mcpur2/Cargo.toml --locked --offline` from
the repository root. The [standalone CPU](cpu-smoke.md) fetches MOVI,
ADDI and HALT through Fabric and halts with R0 = 42 and PC = 8.
[MCPUR2.03](differential.md) compares this profile against unmodified MCPUR.

Run with `-- --supervisor` for the [MCPUR2.04 cold reset](supervisor-reset.md) and private kernel stack.

Run the [MCPUR2.05 TRAP example](trap.md) with `cargo run --manifest-path mcpur2/Cargo.toml --offline --example trap`.

Run the [MCPUR2.06 round trip](eret.md) with `cargo run --manifest-path mcpur2/Cargo.toml --offline --example eret`.

## Fabric investigations

The [migration proof plan](migration-proof-plan.md) defines the next Kleis
obligations, three Petri nets and the criteria for progress and recovery.

The [FM10 object migration contract](object-migration.md) defines ownership,
revocation and completion rules. The [Graph Editor walkthrough](object-migration.md#replay-the-race-in-the-kleis-graph-editor)
compares a missed write with the corrected sequence.

The [FM11 admission net](migration-admission.md) checks concurrent CPU and DMA
pins, timeout quarantine and the conditions for a safe handoff.
The [recovery experiment](migration-recovery.md) reproduces two queue
deadlocks and tests when a protected return slot suffices.
The [FM12 publication experiment](migration-publish.md) checks rollback,
invalidation and forward recovery, and records a Kleis integer discrepancy.
[FM13](migration-contention.md) composes the control path and checks
resource deadlocks, failure containment and repeated-request starvation.

[FM14.01](migration-invariants.md) defines legal initial states, resource
observations and the accepted transition relation for one object.
[FM14.02](migration-invariants.md#fm1402--exclusive-ownership-and-physical-extent-safety)
proves exclusive ownership and physical extent safety across those transitions.
[FM14.03](migration-invariants.md#fm1403--admission-pin-identity-and-retirement)
proves that CPU and DMA pins keep their binding and retire at most once.
[FM14.04](migration-invariants.md#fm1404--copy-fidelity-and-protected-metadata)
checks the copied payload, initialization and tag through publication and cleanup.
[FM14.05](migration-invariants.md#fm1405--identity-rights-and-guest-addresses)
checks event identity, revocation, placement epochs and guest address stability.
[FM14.06](migration-invariants.md#fm1406--recovery-ownership-and-outcome-uniqueness)
checks recovery handoffs, confirmed release and at-most-once notification.
[FM15](migration-progress.md) checks bounded progress and records a
stranded pin when revocation precedes closure and DMA remains silent.

The [teardown analysis and FM15.01–07 plan](teardown.md) covers independent
retirement authority, generation changes and recovery after revocation.

[FM15.01](teardown.md#fm1501--independent-teardown-lifecycle) tests the
candidate recovery path for a revoked object with outstanding pins.

[FM15.02](teardown.md#fm1502--retirement-identities-across-generation-changes)
checks late completions, replay and counter exhaustion across object lifetimes.

[FM15.03](teardown.md#fm1503--teardown-authority-and-non-amplification)
checks controller identity, user rights and payload-independent replies.

[FM15.04](teardown.md#fm1504--physical-isolation-and-safe-reclamation)
checks writer fences, translation invalidation and scrub before reuse.

[FM15.05](teardown.md#fm1505--shared-ownership-and-teardown-quotas)
checks last-holder closure, retained charges and independent admission under churn.

[FM15.06](teardown.md#fm1506--recovery-service-and-starvation)
checks reserved service, internal waits and starvation under repeated admission.

[FM15.07](teardown.md#fm1507--migration-and-teardown-handoff)
checks publication races, controller reset, final destruction and reuse.

[FM16.01](implementation-evidence.md) starts standalone implementation
evidence with a serialized Rust Fabric fixture and 46 replay schedules.
The pilot is separate from the future guest-executing CPU.

[FM16.02](concurrent-drain.md) exercises two independent transaction slots,
posted writes, closure races and separate invalidation receipts.

[FM16.03](copy-recovery.md) checks interruptible copying, rollback
and forward recovery across the publication boundary.

[FM16.04](controller-restart.md) checks warm worker restart, executor
fencing and result delivery across a lost acknowledgement.

[FM16.05](executor-fence.md) checks whether queued, dispatched or
completed controller commands can survive a premature executor fence.

[FM16.06](endpoint-replay.md) checks retained endpoint events, queue
backpressure and replay across a second worker stop.

## Milestones

| ID | Acceptance evidence |
| --- | --- |
| MCPUR2.01 | [Dependency and ownership audit](audit.md), reproducible reference probes and drift check |
| MCPUR2.02 | [Standalone CPU run](cpu-smoke.md), isolated offline build, final state and fault checks |
| MCPUR2.03 | [Differential execution](differential.md) across 1,543 scalar fixtures, plus an unsupported ADD control |
| MCPUR2.04 | [Supervisor cold reset](supervisor-reset.md), private kernel bank and invalid binding tests |
| MCPUR2.05 | [Atomic TRAP execution](trap.md), isolated first stack store and containment against the [SH03 model](../docs/Trap-entry.md) |
| MCPUR2.06 | [Guest ERET round trip and quarantine](eret.md) against the [SH04 contract](../docs/Trap-return.md) |
| MCPUR2.07 | [Linked kernel boot](linked-boot.md) from reset through guest-controlled user entry and a syscall |
| MCPUR2.08 | [Guest syscall policy](guest-policy.md) with identical requests and a one-byte kernel change |
| MCPUR2.09 | [Timer preemption and pending-source arbitration](timer.md) with two shared-map contexts |
| MCPUR2.10 | [Two isolated processes](processes.md) with private text, stacks and saved-state validation |
| MCPUR2.11 | [Supervisor UART](console.md) with polled reset and timer output, bounded FIFO and denial tests |
| MCPUR2.12 | [Compiled nested calls](nested.md) across reset, user and service with reference comparison |
| MCPUR2.13 | [Versioned firmware handoff](handoff.md), cold data and BSS startup, guest vector installation and a timer observed by init |
| MCPUR2.14 | [Hardware Fabric grants](guest-fabric.md), generation-checked reuse and a protected init frame across timer and TRAP |
| MCPUR2.15 | [Guest scheduling](guest-schedule.md), child creation, timer dispatch, fault handling, wait and slot reuse |
| MCPUR2.16 | [Integrated kernel](integrated.md), Rust quota policy, protected console requests and Rust-to-C link probe |
| MCPUR2.17 | [Guest block storage](storage.md), two directory versions, cold reset, short I/O and interrupted updates |
| MCPUR2.18 | [Guest linker and admission](admission.md), typed import, exact image launch, [BA155 byte sites](ba155.md) and [FPGA design](ba155-fpga.md) |
| MCPUR2.19 | [Native Rust kernel audit and cross-compilation](../docs/Native-kernel-audit.md), in progress |
| MCPUR2.20 | Boot the same kernel on anka-qemu with the OS bridge disabled |

After .03, keep comparing common behavior. Record each deliberate difference
with its model, negative test and trace. A mismatch with no reviewed
explanation blocks promotion. These milestones refine the [SH roadmap](../docs/Anka64-self-hosting.md#delivery-sequence).
They do not close the standalone QEMU or system rebuild requirements.

## Synchronization

The [reference audit](audit.md#reproduce) runs separately against Anka.
Its broad watch list identifies current dependencies, including hosted
ones that MCPUR-2 must eliminate. It is not a list of files to import.

Add an opt-in comparison to the [existing coordinator](../docs/sync-anka.md)
once standalone execution works. Report drift in reused hardware sources
and require review before incorporating changes. Record toolchain, input
and output hashes separately. The hosted and standalone builds must each
remain usable when the other project changes.

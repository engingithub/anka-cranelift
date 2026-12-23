# MCPUR-2 · Standalone Anka64 development

MCPUR is the Rust CPU emulator in Anka. MCPUR-2 is the proposed experimental
machine in this repository. The immediate goal is to boot a small kernel
and execute a complete syscall without invoking the host OS implementation.
Rust can implement the CPU and devices while guest instructions implement
the kernel. The long-term goal remains a guest-built Rust OS and Fabric.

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
Guest code implements scheduling, syscall policy, Fabric software and
drivers. The same guest image should eventually run on QEMU and FPGA.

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

## Next CPU milestone · MCPUR2.02

The standalone crate already builds with an independent lockfile.
The [hardware responsibility map](hardware-contracts.md) and the FM16
experiments support starting a fixed-placement CPU now. Keep live moves
out of the boot path. The current executables exercise Fabric and do
not yet fetch or execute guest instructions.

The [CPU audit handoff](audit.md#handoff-to-mcpur202) calls for a bounded
fetch, decode and execute loop. Add a host executable, CPU state and
a trusted way to provision a sealed instruction image before execution.
Fetch through Fabric. Require no sibling checkout, guest compiler or
host OS callbacks.

Proposed first acceptance fixture, derived from Anka
[descriptors](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/desc.rs),
[encoding](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/isa.rs)
and [HALT handling](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/core.rs#L1474-L1480).
Start at PC zero with 32-bit little-endian instruction words.

| PC | Word | Instruction |
| ---: | --- | --- |
| 0 | `0x58000028` | `movi r0, 40` |
| 4 | `0x40000002` | `addi r0, r0, 2` |
| 8 | `0xf8000000` | `halt` |

Expect R0 = 42, PC = 8 and a halted termination reason. Test invalid
fetch, unsupported instruction and budget exhaustion separately.
This is a proposed fixture, not an execution result.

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
| MCPUR2.02 | Build the independent host Rust executable from a clean checkout. Run a hand-encoded Anka64 smoke program and verify final CPU state without hosted services |
| MCPUR2.03 | Run identical fixtures against unmodified MCPUR and MCPUR-2 before semantic changes. Compare registers, flags, memory effects, faults and event traces |
| MCPUR2.04 | Reset to a specified supervisor context with independent kernel resources. Reject invalid boot bindings before user admission |
| MCPUR2.05 | Demonstrate [atomic TRAP](../docs/Trap-entry.md) through the first kernel stack store and contain entry failures |
| MCPUR2.06 | Demonstrate [validated ERET](../docs/Trap-return.md) and quarantine on invalid publication |
| MCPUR2.07 | Boot a minimal linked kernel from reset and enter user code without a host process loader |
| MCPUR2.08 | Trace allowed and denied syscalls through guest code. Changing guest policy alone changes the outcome |
| MCPUR2.09 | Deliver timer interrupts and switch contexts without losing pending events |
| MCPUR2.10 | Preempt two isolated processes and reject cross-process use of saved state |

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

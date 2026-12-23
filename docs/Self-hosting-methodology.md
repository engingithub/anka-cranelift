# Architecture decision · How we measure progress toward self-hosting

**Status** Proposed for the Anka, Anka Cranelift and Anka QEMU projects.

**Decision** Keep the Rust implementation as a behavioral reference. Require
a separate boot test for claims that a feature runs independently in the
guest. Prioritize a complete reset-to-return test before expanding the
guest storage stack.

## Why the distinction matters

A Rust test can construct a process, invoke syscall machinery and inspect
the resulting Rust structures. It can pass even when no guest instruction
installs a vector, saves a register or switches a stack. Adding more such
tests improves reference coverage while leaving the guest unable to boot.

[SH04](Trap-return.md) exposed a concrete example. Revoking the caller's
text during service allowed the reference CPU to pop the event and return.
The following fetch correctly faulted. Under the proposed containment
contract, the kernel needs the original image available when return fails.
The difference is observable even though both paths deny execution of
revoked code.

Use the architecture contract to decide expected behavior. When the
reference and the proposed contract disagree, record both outcomes and
resolve the decision in Anka before treating either as the QEMU oracle.

## Record evidence for each feature

Track each feature in the owning repository with its owner, machine
profile, revisions, test command, expected failure case, observed outcome
and remaining gaps. Record the levels independently. A hardware run alone
says nothing about the scope of a proof.

| Level | Evidence |
| --- | --- |
| L0 | A written architecture contract specifies inputs, authority, state changes and failure behavior. |
| L1 | A checked model states assumptions, invariants, negative examples and bounds. |
| L2 | Rust reference tests demonstrate behavior, including known deviations from the contract. |
| L3 | Anka64 machine code implements the feature. Identify the linked code and any remaining host dependencies. |
| L4 | The standalone QEMU machine runs that code with the development bridge removed and no host implementation of the feature. |
| L5 | Matching physical hardware runs the same image with equivalent guest-visible results. |

For example, the revised ERET proposal has L0 and conditional L1 evidence.
The [Rust probes](../tests/trap_return.rs) characterize the existing L2
implementation and expose gaps. Executing an encoded ERET in a host harness
does not establish that the guest kernel implements syscall dispatch.

## Divide the work by responsibility

| Owner | Next deliverable |
| --- | --- |
| Anka | Inventory host operations and assign each to CPU, device, firmware, kernel, userspace or test observation. Define the privileged interface and update reference tests. |
| Anka Cranelift | Maintain the experimental models and build traceable guest artifacts. Exercise the Rust kernel and Fabric compilation path alongside small assembly boot fixtures. |
| Anka QEMU | Emulate the specified hardware, start at reset and collect architectural traces. Provide a standalone build that excludes the execution bridge. |

Classify Fabric operations individually. Specify which checks the CPU must
enforce even against supervisor code, which resources firmware establishes
at reset and which policy decisions guest software owns. A host device
model may carry UART bytes. It must never choose a process, authorize a
syscall or manufacture a successful return.

## Parallel development

The [MCPUR-2 plan](../mcpur2/README.md) keeps hosted userspace work in Anka
independent of the standalone CPU experiment. Use the Rust emulator to
exercise the first guest path before repeating the test on standalone QEMU.

## First acceptance test

1. Build a minimal kernel and a user program. Record source revisions,
   image hashes, entry points, the link map and the QEMU build configuration.
   A handwritten assembly fixture is sufficient for this first experiment.
2. Boot from reset. Guest code provisions the supervisor stack and vectors,
   establishes the caller's authority and enters user mode.
3. Have the application issue TRAP. Trace the transition to the linked
   kernel handler, the protected save and the switch to supervisor authority.
4. Execute guest policy for one allowed and one denied request. Return
   through ERET. Check the continuation PC, SP, registers, pointer tags,
   result lanes, privilege, domain and interrupt state against the contract.
5. Change only the guest policy and verify that the result changes on the
   same emulator. Remove the handler and require the specified failure.
   Fail the run on fallback to host services, missing trace evidence or timeout.
6. Inject a stale target before publication, an inconsistent event, a
   replay and a pending interrupt. Check that failed returns expose no
   partial caller state. Distinguish revocation after successful publication,
   which ordinary fetch checks must still enforce.

Compare architectural events across the reference and standalone runs.
Keep expected differences explicit until resolved. Archive the commands,
artifacts, traces and first mismatch so another developer can reproduce it.

## Milestone decision

Resolve [entry](Trap-entry.md) and [return](Trap-return.md) together.
Agree on supervisor validation, independent kernel and caller bindings,
destination revalidation, atomic consumption and quarantine semantics.
Implement the contract in the reference CPU and QEMU, then run the
[bridge retirement test](Anka64-self-hosting.md#bridge-retirement-test).

The first successful round trip demonstrates one path. Closing SH04 also
requires guest scheduling, preemption, process lifecycle and isolation
across two processes. SH05 device and filesystem design can proceed in
parallel. Defer reliance on guest storage for boot and recovery until the
underlying privilege transitions work independently.

Keep the [delivery sequence](Anka64-self-hosting.md#delivery-sequence)
as the project roadmap. A cross-built image can establish L4 for a feature.
Self-hosting still requires the guest to rebuild its own Rust OS and
Fabric software, install the result, reboot and repeat.

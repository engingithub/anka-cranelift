# SH02 kernel authority and resource availability

**Status** — conditional proof for the [SH01 entry model](Kernel-entry.md).
The reference CPU still uses hosted dispatch. This is the authority work
for the [standalone machine milestone](Anka64-self-hosting.md#delivery-sequence).
The ROM, UART and timer acceptance test in that roadmap remains open.

## Finding

**The current CPU cannot yet guarantee independent kernel entry.** TRAP
changes privilege but retains the caller's domain, address map and stack
pointer. The hosted vector executes HALT without touching the stack. A
successful fetch therefore leaves the first real handler stack access
untested.

The experiment below separates permission to fetch an instruction from
permission to restore the saved context. U is the caller domain and K is
a distinct supervisor domain. The vector is mapped in both experiments.

```text
TRAP saves caller U
  |
  +-- keep U, grant vector RX only to K
  |     first supervisor fetch -> NoCapability
  |
  +-- harness selects K, grant vector RX to K
        first supervisor fetch -> ERET decoded
        saved U differs from active K -> ControlFlowViolation
        event retained, no caller restoration
```

The existing equality check protects against a substituted caller. Removing
it would discard that protection. The proposed replacement must authenticate
K as the authorized handler and U as the destination bound to this event.

**Deadlock freedom does not imply uninterrupted service.** For example,
SH01 permits `request → fetch → emergency → critical-stop` when normal
fetch and then emergency resources fail. The editor can record that stop
at its observation sink. The machine has still stopped. SH02 excludes
resource loss only under the assumptions below.

![Kleis explorer showing a reachable critical stop with one saved frame and no graph deadlocks](images/kernel-entry-stop.png)

*The [SH01 editor net](Kernel-entry.md#graph-editor-and-explicit-token-firing)
at S10 retains the caller frame. The only remaining action records the stop.
The [SH03 stack experiments](Trap-entry.md) test what happens when a real
store replaces the hosted HALT gate.*

## Decision

Require a protected entry bank on each core before enabling user execution.
The first supervisor instruction cannot provision the very authority needed
to fetch itself. Install and validate the bank at trusted boot. Reject
admission if any required reservation fails. Keep the normal Fabric
permission checks for supervisor requests. Never repair missing execute
authority by granting a general supervisor bypass.

For one admitted caller, one unblocked synchronous request, one core and no
nested delivery, **any finite sequence of mediated user effects between CPU
steps preserves the resources needed by the normal entry path**. This holds
in the proposed model if boot is valid, every effect is covered, the CPU
selects the protected bank atomically and hardware remains healthy. Given
a valid return binding and execution of enabled steps, SH01 then resumes
or returns a denial in four firings. A failed binding still enters emergency.
This is a statement about control and resources. It gives no assurance that
the caller's next instruction is still mapped, that service results are
correct or that a blocked operation will complete.

## Reference audit

Inspected Anka `b1c0b0960b8675c2728938b4ea2dfa175a15183f`.
Paths below are relative to `anka/src/anka64/`.

| Boundary | Observed implementation | Consequence |
| --- | --- | --- |
| Process admission | `os.rs:1375–1450`, `prepare_process` allocates a process stack and a separate 4 KiB trap object. It initializes the vector with HALT, seals it and grants RX in the process domain. The core maps both and starts with process SP. | Caller text and vector have separate generations. Both rely on the same domain. The trap page is a hosted dispatch point. |
| TRAP | `core.rs:430–445,1436–1448` saves context, masks interrupts and raises privilege. The saved contexts and event headers are pushed to vectors. | No automatic domain, map or SP replacement. The push path provides no architectural proof of reserved event capacity. |
| First fetch | `core.rs:1109–1134` and `core/addressing.rs:40` use the active mapping, agent and domain. `fabric.rs:1032–1042,1076–1110` validates live object state, generation, range and permission. Protected pointer stacks additionally check owner and CPU registration. | A supervisor bit cannot substitute for an RX ticket. Switching the domain alone can also strand the stack. |
| Grant lifetime | `fabric.rs:309–326,510–549,611–629` and `os.rs:3301–3329,4205–4250` distinguish object revocation, sealing and dropping a handle. Plain grants carry no authority ID. `SYS_CAP_DROP` targets a linked ID after preflight. `SYS_SEAL` requires whole-object SEAL. | Dropping a user handle does not directly name the plain vector grant. Revoking the backing object would invalidate every old ticket. These are different powers. |
| Reclamation and placement | `os.rs:1960–1979` reclaims the process stack, trap object and domain. `fabric.rs:252–276` checks physical overlap during placement. | A future bank must outlive process teardown, including extent recycling. Coverage must include direct writes, aliases and DMA. |
| Dispatch and return | `os.rs:2620–2678,5710–5720` handles HALT, faults and host return. `core.rs:982–1007,1449–1469` validates saved domain equality before consuming the frame. | A bare switch to a kernel domain breaks ERET. Validate the active kernel identity and saved caller identity separately before atomically restoring the caller. Keep the rejection checks. |

The [reference tests](../tests/kernel_authority.rs) execute encoded TRAP
on the Rust core. The harness creates separate sealed caller and vector
objects with an intentionally unmapped SP. It injects changes after TRAP.
These are controlled experiments. They do not demonstrate permission for
guest code to revoke an arbitrary object, destroy a domain or switch banks.

| Scenario | Result on the reference core |
| --- | --- |
| Live vector, or caller text revoked after entry | HALT fetched, saved event outstanding |
| No vector grant, grant only in a different domain, or process domain destroyed | `NoCapability` |
| Vector revoked after entry | `StaleGeneration` |
| Only three bytes of RX for a four-byte fetch | `WrongPermission` |
| Harness selects a distinct domain with RX on an ERET vector | `ControlFlowViolation`, saved event retained |

## What boot and the machine must provide

1. Install an immutable entry descriptor containing an aligned vector,
   supervisor map, live kernel domain and CPU identity, private SP and stack
   bounds, and event storage. Distinguish incarnations across ID reuse.
   Seal executable code before granting RX. Check the entire path, including
   later handler code, control data and stack accesses. Give the active stack
   RW with execution disabled. Protect register images and pointer tags.
2. Charge bank resources before admitting ordinary workloads. Reserve one
   event slot for this single-event model. Never lend the last slot, stack,
   map, grant, or backing storage to an ordinary allocation. Size additional
   banks and define delivery or rejection before supporting nesting.
3. Resolve each mutation to all affected identities and byte intervals.
   Preflight every effect together before commit. Include the reservation
   table itself, allocator metadata, DMA, direct writes, object generations,
   map changes, agent registration and process cleanup. Keep these bindings
   stable while an event is live. Trusted maintenance requires quiescence
   and revalidation. A range that starts outside can still overlap.
4. On entry, atomically reserve and save the caller and activate the bank
   before any supervisor memory effect. On return, revalidate the active
   bank, protected frame, caller incarnation, destination and restoration
   rights. Rejection must quarantine the saved image. Define independent
   emergency resources and a bounded fault policy separately.

## Proof and review boundary

[The Kleis theory](../theories/kernel_authority.kleis) imports SH01.
It adds resource guards to the existing transition system. The structural
editor net intentionally retains the error branches for fault injection.
No extra graph is required to represent these guards.

- KA01–06 check access bounds, admission, binding and positive boot witnesses.
  Arithmetic uses mathematical integers. Concrete width, translation and
  overflow checks remain implementation obligations.
- KA07–09 prove preservation of a protected cell under an arbitrary resolved
  interval update and preservation of reserved capacity under ordinary
  allocation. Equality at every protected key extends to the entire footprint.
  Operation 4 represents only ordinary accounting. Any backing writes must
  additionally pass the byte-interval check.
- KA10–12 and KA16 give closure of normal SH01 phases, endpoint ownership,
  invalid-return diversion and both normal paths. Combine with SH01's
  decreasing rank to exclude an active cycle under the stated hypotheses.
- KA13–15 connect the post-effect resource flags and remaining reserve to
  the SH01 decision, expose slot saturation and preserve boot validity.
  The five logical cells summarize RX, stack, pinning, kernel domain and
  isolation. Their correspondence to real machine state is an assumption.
  Induction permits any finite number of mediated effects. It cannot force
  a CPU step in the face of starvation.

The critical open obligation is completeness of mediation. The theory
assumes exact resolved footprints and a trustworthy boot descriptor.
It does not derive them from the current Rust implementation. A raw write
outside the guard is a counterexample. The kernel bank must have bounded
access to Fabric execution resources as well as memory. Queue progress,
device stalls, stack depth, other cores, interrupts, context migration,
generation wrap and emergency recovery remain open.

## Reproduce

Use sibling `anka` and `kleis` checkouts, Kleis on PATH and the locked
Anka Cranelift dependencies. From the `anka-cranelift` root run

```sh
python3 -B scripts/check-kernel-entry.py
python3 -B scripts/check-kernel-authority.py
cargo test --locked
```

The first checker exhausts SH01's guarded states and compares the editor
net. The [SH02 checker](../scripts/check-kernel-authority.py) requires 16
proofs, eight [deliberate disproofs](../theories/kernel_authority_false_witnesses.kleis),
70 control/frame/bank comparisons, eight detected mutations and the Rust
CPU tests. The 70 comparisons sample five active normal phases, two decisions
and seven environment effects. The quantified obligations provide the
generalization. A parsing error, solver unknown or timeout fails the run.

### Recorded results

At the Anka revision above, with Kleis 1.0.0, both checkers and the full
`anka-cranelift` Rust suite passed.

| Evidence | Observed result |
| --- | --- |
| SH01 guarded model | 19 proofs, 7 deliberate disproofs, 416 guard comparisons and 5 detected mutations |
| SH01 reachability | 13 CPU markings and 15 edges. The editor adds one observation sink and six observation edges. |
| SH02 resource policy | 16 proofs, 8 deliberate disproofs, 70 comparisons and 8 detected mutations |
| Rust tests | 65 existing tests and 3 new CPU tests covering 8 scenarios, 0 failures |

The Rust tests record current behavior, including expected faults. A future
implementation that changes these outcomes should retain coverage of the
hosted profile and add explicit expectations for the standalone profile.

## SH03 entry and return acceptance tests

These are proposed tests for the kernel-entry portion of SH03. Run the
same guest image on the reference CPU and standalone QEMU once supported.
Record the PC, privilege, domain, map, SP, frame depth and Fabric decision
at each boundary.

| Experiment | Required observation |
| --- | --- |
| Enter with unmapped user SP and exhausted ordinary allocation | Save one protected event, select K and execute the first fetch and stack write using only reserved resources. |
| Revoke caller text after entry | The handler can still run. Validate the return destination independently and handle an unavailable caller explicitly. |
| Permit or deny a request with a valid caller | Restore U, its map, SP, register values and pointer tags except for authorized results. Consume the event exactly once. |
| Substitute the active handler or saved caller | Reject before restoring any caller state. Keep the protected evidence intact. |
| Omit a required reservation at boot | Refuse user admission before the first TRAP. |
| Lose a trusted resource after admission | Follow the defined emergency path without retrying the failed vector. Record reset or stop as a service failure. |

A passing run must show the guest handler executing without host syscall
dispatch. Nested delivery, blocking and multicore progress require separate
models and tests.

Keep this candidate in `anka-cranelift` until a concrete admission and
entry implementation can replay the contract. The next boundary to test
is TRAP through the first supervisor fetch and stack write with user
resources unavailable, followed by a validated return or a defined fault.

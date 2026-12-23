# MCPUR-2 hardware responsibilities before FM16

**Decision proposed for review.** Put the authoritative binding, admission
gate and retirement record in hardware Fabric. Keep that record outside
the reset domain of the worker executing recovery. A controller restart
must never reconstruct the live side by inspecting which extent looks
complete. Both images can be identical immediately before publication.

This is a design and traceability map. The [CPU audit](audit.md) covers
reference MCPUR. The [first Rust fixture](implementation-evidence.md) covers a
serialized subset. The [standalone CPU](cpu-smoke.md) now exercises instruction fetch. File names below are proposed ownership boundaries.
The event names are model vocabulary, not new guest instructions.

## Machine boundary

| Owner | Responsibility | Boundary test |
| --- | --- | --- |
| Guest firmware, kernel and Fabric software | Establish trusted resources, choose movable RAM and destination, authenticate policy decisions, manage references, admission budgets and drivers. Request scoped retirement only after a final policy decision. | Changing guest policy can change admission. No caller can supply a trusted identity, physical binding or completion bit. |
| CPU · `cpu.rs` | Derive principal, domain, privilege, operation and logical span for fetch, loads, stores, pointer operations and trap paths. Commit results or deliver precise faults. | A stale user pointer and a supervisor request outside delegated scope both fail. TRAP and ERET preserve protected state. |
| Fabric · `fabric.rs` | Check whole logical span, rights, lifetime, gate, placement and protected physical ownership. Serialize all aliases, including DMA, with closure and publication. Own protected tables, arbitration and recovery transitions. | An address valid in RAM but outside its object fails before any effect. No direct guest remap. |
| Physical memory · `memory.rs` | Enforce installed physical ranges, overflow checks, RAM versus device decoding and protected sidecar updates on every backing access, including copy and scrub. | A valid logical offset mapped beyond RAM fails. A store cannot leave stale pointer authority. |
| Endpoints · `devices.rs` | Bind device identity to its port, submit through Fabric, account for queued, posted and downstream effects, support path isolation and report completion. Model trusted copy and scrub engines separately from ordinary DMA. | An interrupt, a reset request and a device reply each fail to release a pending writer. |
| Delivery · `interrupts.rs` | Latch pending events and deliver according to masks and priority. Acknowledging delivery leaves protected work records intact. | Mask, deliver twice or lose a wakeup. Polling the protected record still finds the same obligation. |
| Machine · `main.rs` | Load the fixture before reset, advance CPU and devices, inject scheduled test faults and observe transitions. | No host syscall, guest scheduling decision, synthetic evidence or hidden progress callback. |

Use the same split on QEMU and FPGA. Route translated CPU access, device
bus masters and any fast path through equivalent checks. Invalidate stale
translated code as well as data mappings. An uncached endpoint may
acknowledge immediately only if it cannot retain any old translation or
effect. Exclude MMIO, ROM, active kernel and recovery storage, page tables
and permanent pins from the first movable profile.

## Protected state

The tables use the executable model's field names. M denotes the
[FM14 state](../theories/fabric_migration_invariants.kleis), T the
[retirement record](../theories/teardown_identity.kleis), E the
[reclamation evidence](../theories/teardown_reclamation.kleis) and H the
[FM15.07 product](../scripts/check-teardown-handoff.py). H includes
observer history. Implementations may derive it from a trace.

| State | Fields | Authoritative representation and reset rule |
| --- | --- | --- |
| M | phase reverse epoch attempt live | Fabric stores the attempt, orientation, gate phase, grant and placement version. Derive the active side from publication and orientation. Preserve the old attempt until notification. |
| M | cpu ct dma dt | Fabric retains one slot and high-water ticket per port. Idle, pinned and replied with effects pending are distinct. |
| M | prefix cpu_ack dma_ack | Copy reports a contiguous prefix. Fabric retains it and separate translation receipts scoped to the attempt. |
| M | src src_init src_tag dst dst_init dst_tag | Memory owns both images and protected metadata. Model samples refer to the attempt's source and private candidate, independent of absolute address order. |
| T | phase original public | Fabric retains the retirement phase and original generation independently of the visible tombstone. A move changes placement epoch, never lifetime. |
| T | cpu ct dma dt | Transfer outstanding work once. The simplified busy bits must still refer to the original port records, including prior replies. |
| E | blocked queues posted downstream visible domain | Endpoint and interconnect witnesses certify the complete isolation domain, blocked issue, drained queues, settled writes and visibility. Fabric checks scope and consumes evidence. |
| E | invalidated unshared | Translation owners attest each invalidation. Protected ownership accounting establishes final departure. Never inherit a migration receipt into teardown. |
| E | zero init tag | Scrubber confirms zero payload and cleared initialization and tags. Here init and tag mean clearing evidence, unlike the stored image bits. Require visibility too. |
| H | mark retire moved published result scrubbed | Fabric records the active protocol, publication decision, pending or consumed outcome and release per extent. The checker records ordered scrub history to detect duplicate cleanup. |
| H | reset | Reset supervisor holds a suspension latch and controller incarnation independent of the work record. The model represents one interruption. |
| H | issued settled replied answered | Per-port outcome and effect ledgers are independent. These counters summarize ticket histories. A reply can answer without settling a write. |

Also bind every transition to object ID, guest base, size, physical extent
and owner, original generation, placement epoch, authenticated requester
and role. Retain each accepted span, operation, permissions, remaining
effects, port and ticket. A migration attempt, controller incarnation,
placement epoch and client generation have distinct namespaces. Validate
all applicable identities before mutation. Reject wrap, never reuse a
live identifier and keep a saturated tombstone closed. Use checked
half-open ranges and verify disjointness against unrelated allocations.
Protect bounds and provenance along with tags. The single-cell proof
does not establish arbitrary multi-cell or alias behavior.

## Commands, witnesses and atomic effects

M names the [migration net](../scripts/check-migration-protocol.py)
events. The two copy reports instantiate progress and bad_image
instantiates rejection. T numbers are local to the retirement relation,
independent of M opcodes. H adds the supervisor and transfer events.
The producer supplies evidence. Fabric validates it against the protected
record and commits the change. An untrusted positive flag is insufficient.

| Path | Events | Producer and required effect | Adverse replay |
| --- | --- | --- | --- |
| M | issue_cpu issue_dma | CPU or DMA submits. Check a fresh ticket and pin the binding before acceptance. | Race closure through another alias. |
| M | reply_cpu reply_dma | Port records an answer while retaining physical custody. | Delay a posted write past the reply. |
| M | fence_cpu fence_dma cancel_cpu cancel_dma | Endpoint proves final visibility or no effect for cancellation. Settle exactly once. | Replay stale ticket or cancel after reply. |
| M | isolate_dma | Trusted isolation controller fences the entire path in quarantine. | Omit downstream drain. |
| M | close | Fabric reserves private extent and recovery credit, closes admission and takes the holder census atomically. | No destination or credit leaves the binding intact. |
| M | capture | Fabric fixes the baseline after all holders settle. | Race a write with capture. |
| M | drain_timeout drained_abort | Timer routes to quarantine. Recovery waits for actual drain before rollback. | Withhold final and isolation. |
| M | copy no_engine | Trusted engine accepts private work or declines before issue. | Refuse after reservation. |
| M | half_copy full_copy | Engine advances contiguous data and initialization. Publish no tag for a partial cell. | Skip a chunk or forge a tag. |
| M | finish failed_fence | Engine proves no future effects. Complete image proceeds to decision, fenced failure to rollback. | Complete bytes with the engine still active. |
| M | copy_timeout late_fence | Timer retains engine custody. Late fence permits rollback only. | Deliver remaining chunks after timeout. |
| M | publish reject bad_image | Fabric rechecks rights, image, reservation, identity and epoch headroom. Switch binding, ownership, epoch and decision together or preserve the drained source. | Revoke on either side of publication. |
| M | ack_cpu ack_dma | Each translation owner invalidates the obsolete binding and returns its own receipt. | Duplicate one receipt in place of the other. |
| M | fault authorize | Recovery contains a published fault and permits old-source scrub only after both receipts. | Attempt rollback after publication. |
| M | scrub | Scrubber confirms clearing the obsolete side. Fabric releases it and records commit or abort together. | Reset between authorization and confirmation. |
| M | notify | Protected result sink consumes the matching attempt once. Reopen only with a live grant. | Interrupt delivery or replay a consumed outcome. |
| M | revoke | Policy withdraws the grant without dropping pins or changing placement. | Revoke before close with silent DMA. |
| T | 1 2 | Authorized CPU or DMA pins the live lifetime. | Admit through a closed grant. |
| T | 3 | Policy latches final retirement with closure and a discoverable pending record. | Drop only one shared reference. |
| T | 4 5 | Scoped controller claims the record. Trusted timeout changes custody state only. | Substitute controller or expire an active write. |
| T | 6 7 8 | Port final or independent DMA isolation settles original debt. | Match the public generation instead of the original. |
| T | 12 13 | CPU and DMA return fresh retirement invalidations after drain. | Replay an earlier migration receipt. |
| T | 9 10 | Claimant authorizes unshared scrub. Trusted visible clearing permits release and charge return. | Clear bytes while leaving initialization or tags. |
| T | 11 | Trusted allocator recreates clean storage at a fresh generation with no inherited grant. | Reuse the same physical address and replay old work. |
| H | destroy | Supervisor latches final destruction even while the worker is paused. Active migration retains custody. | Destroy while a result awaits consumption. |
| H | reset fenced_resume | Suspend without losing state. Fence the prior execution and resume the same authenticated claimant with a fresh incarnation. | Restart without fencing or lose the claimant. |
| H | handoff | After migration notification or idle revocation, transfer surviving side and pins to retirement with fresh receipt state. | Scrub the same extent twice. |

## Cross-cutting decisions and outstanding evidence

| Contract | Hardware obligation | Evidence still needed |
| --- | --- | --- |
| [FM10](object-migration.md), [FM11](migration-recovery.md), [FM14.01–03](migration-invariants.md) | Fabric serializes extent reservation and admission. Hold pins until the last possible physical effect. Only ordinary movable RAM enters the first profile. | Replay the [placement discrepancy](placement-investigation.md) and [device schedules](device-placement.md) through CPU and DMA aliases. Include no space, no credit, partial effects and late writes. |
| [FM12](migration-publish.md), FM14.04–06 | Memory preserves data and protected metadata. Fabric publishes one authoritative side with a fresh epoch. Keep the obsolete side charged through confirmed clearing. | Show reset cannot expose a torn binding, old code or stale tag. Check both sides and an unrelated extent before and after each boundary. |
| [FM15](migration-progress.md), [FM15.01–04](teardown.md) | Retain discoverable work even before controller claim. Authenticate policy, controller, endpoint and scrubber separately. Cleanup conveys no user rights, payload access or authority to publish. | Exercise the stranded DMA pin, wrong claimant, forged scope, missing fence components and replay after generation change. An absent witness leaves the extent charged. |
| [FM15.05](teardown.md#fm1505--shared-ownership-and-teardown-quotas) | Fabric tracks sponsor, holders and stage (free, sponsor only, borrower only, both, closed, scrubbing). Reserve the fixed-size extent, two pin slots and one cleanup record before opening. Coalesce duplicate drops. Keep charging the original sponsor through disconnect and scrub. | Fill A's quota and show B can still start. Account for migration's extra private destination separately. Define byte budgets before variable sizes and prevent new sessions from bypassing charges. |
| [FM13](migration-contention.md), [FM15.06](teardown.md#fm1506--recovery-service-and-starvation) | Provision a nonmovable recovery stack, runnable worker and independent return capacity. Retain pending evidence, busy operation and preference. Keep separate turn state for destination, return and worker arbitration. Yield the stack before waiting. | Reproduce the parked stack, frozen stack, exhausted credits and starvation loop. Show ready work receives service under churn. A single handler assumes no nested waits and upstream evidence retention. |
| [FM15.07](teardown.md#fm1507--migration-and-teardown-handoff) | Reset supervisor preserves the protected record and blocks old commands. Final destruction may still latch. A migration owns obsolete cleanup through notification. | Inject reset at every recorded phase. Check both [publication orders](teardown-handoff.json), interrupted delivery and same-address reuse. Demonstrate a real fence before restart. |

### What must survive a controller interruption

* Keep the record and pending evidence in an independently powered or
  reset-isolated machine component for the modeled warm reset. Resetting
  a Rust worker must not reconstruct this state from guest memory. Specify
  the analogous QEMU reset scope and FPGA reset domains before comparison.
* Serialize the decision with the physical binding and allocator ownership.
  Before publication, rollback clears the private destination. After it,
  forward recovery clears the old source. Final teardown clears the survivor.
  Confirm both translations separately for each cleanup that requires them.
* An interrupted command can have an outstanding physical effect. Fence
  the previous executor before accepting a fresh command incarnation.
  Preserve old operation identities for authentic finals. Keep results
  until an idempotent sink consumes them. Interrupt delivery alone cannot
  close a result slot.
* If fencing, the protected record or the original claimant is unavailable,
  deny reuse and contain the affected resources. Loss of the record requires
  containment of the entire uncertain scope. Replacement authority, cold
  reset, power loss, nested faults and torn records require separate design
  and evidence. Never infer quiescence from an empty reinitialized table.

### Review boundary for FM16

Start with the [standalone build](README.md#milestones) and an uncached
fixed-placement fixture. Leave live moves disabled until implementation
evidence supports them. A refusal or deferral before acceptance is legal.
Record its reason and show no reservation, pin or data changed. An accepted
move needs one recorded outcome. A timeout retaining debt is unfinished.

For each future replay capture the input profile and schedule, event
order, authenticated actor, identities, requested span, effective rights,
before and after protected state, ownership, image and tag changes, queue
charges, receipts, fault or refusal and outcome. Keep this privileged
trace outside guest visibility. Compare against the permitted transition
and retain the shortest divergent prefix. Check progress separately from
safety. The finite runs assume eventual responses and scheduled recovery.

Run `python3 -B scripts/check-hardware-contracts.py` from the repository
root to compare the two tables against the existing model vocabulary.
The check covers FM14 state, FM15 migration events, retirement records,
reclamation signals and reachable operations, and FM15.07 product fields
and additional actions. It catches missing, duplicate and unknown entries.
It does not validate the prose, the separate quota and service policies,
or any hardware implementation. FM16.01 records separate implementation evidence.

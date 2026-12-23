# FM10 · Live object migration contract

**Status** Proposed standalone Anka64 contract. The first executable
model covers admission and selected state invariants. See the
[proof plan](migration-proof-plan.md) for FM11–FM16 and the
[control model](migration-verification.md) for timeout and recovery.

**FM10 finding.** Fabric must close admission and count outstanding
requests as one observable event. Otherwise the copy can miss a write
that Fabric already accepted. The [editor walkthrough](#replay-the-race-in-the-kleis-graph-editor)
shows the same byte ending up with two different values.

## What FM10 checked

| Kleis obligations | Question |
| --- | --- |
| MS01–MS03 | Can the candidate overlap another extent, overflow the address range, or leave the active binding unowned? |
| MS04–MS06 | Can a stale reply retire a request, or can the mover capture a baseline with an outstanding writer? |
| MS07–MS08 | Does an effective write reach the copied byte, and can an incomplete pointer cell acquire a tag? |
| MS09–MS12 | Can incomplete state, an exhausted version or a stale alias authorize publication or access? |
| MS13–MS14 | Which binding survives each ordering of publication and revocation, and can authority return after revocation? |

## Objective and boundary

Recover a contiguous physical extent without changing the application's
object identity, virtual addresses or rights. The guest allocator chooses
a movable object and a destination. Fabric controls admission and binding
changes. A trusted copy engine transfers bytes and protected metadata.
Every alias, including a device mapping, must reach the same gate.

Start with one ordinary RAM object O, an unrelated object U, disjoint
source and destination extents A and B, one CPU port and one DMA port.
Exclude ROM, MMIO, permanent pins, page tables, the active kernel stack
and any resource needed by the migration or recovery path. The controller
may decline a request. A guest has no raw physical remap operation.

## Required state

| Record | Fields and invariant |
| --- | --- |
| Object | Object ID, lifetime generation, size, live rights, active base, placement version, admission gate. One binding is authoritative even when normal access is closed |
| Extent | Base, length, owner and disposition among free, live, reserved, quarantine and scrubbing. A private destination is never allocatable. U must remain disjoint and unchanged |
| Request | Port, ticket, object ID, generation, version, operation, permissions, offset, length, remaining effects. Queued, posted and partial work holds custody until fenced |
| Migration | Attempt ID, source and candidate, phase, old holders, reserved cleanup credit, copy prefix, copy fence, outstanding invalidations, cleanup owner and outcome |
| Image | For each offset, data and initialization status. For each protected cell, tag, bounds, provenance and covered byte interval. All aliases resolve through the current binding |
| Acknowledgement | Attempt or requester identity, operation ID, issuer, terminal status and whether all physical effects are fenced. A duplicate must never decrement a second holder or notify twice |

Propose unsigned 64-bit coordinates and counters with checked arithmetic
and representable exclusive ends. Reserve ticket zero. Refuse operations
requiring an unavailable successor before wrapping. Never reuse a request
or migration identity while an old completion could arrive. If another
width is chosen, rerun the boundary checks. The Kleis projections use
integers and explicit bounds. The complete finite-state implementation
of these records remains future work.

## Ordering rules

1. **Reserve.** Refuse disabled or ineligible migration, stale authority,
   insufficient space or cleanup credits, an existing move, or exhausted
   identities. Reserve B and the resources for cleanup before blocking O.
   A refused attempt leaves the original state unchanged.
2. **Close.** Serialize admission with the holder census. A request
   accepted before closure must be accounted for. A competing request
   after closure retries without consuming old-binding resources.
3. **Drain.** Match every completion to its exact issuer and ticket.
   Outstanding means capable of a future effect, even if software has
   already observed a timeout. Capture the baseline only after the last
   effect is visible. Cancellation can discard a write only if it has
   produced no effect and cannot do so later. Already committed partial
   effects belong to the baseline.
4. **Copy.** Keep B private. Carry the drained image and initialization
   state across chunks. Expose no valid pointer tag for a partial cell.
   Compare all protected metadata before publication. A byte-only copy
   cannot preserve authority.
5. **Publish.** Serialize with revocation and recheck identity, generation,
   rights, version, reservation and image completion. Atomically switch
   active ownership and the Fabric binding from A to B. Increase only
   the placement version. Existing logical capabilities still require
   fresh validation. Retire stale translations before reopening.
6. **Finish.** Keep A charged until fenced, invalidated and scrubbed.
   Release A and reopen B to authorized requests. Before publication,
   abort keeps A and its drained writes, then fences and scrubs B. After
   publication, finish forward or contain the object. Notify the caller
   once. Neither a deadline nor a reset request authorizes reuse.

A port reset may clear a pin only with a trusted acknowledgement that
covers queued, posted and outstanding downstream effects. A controller
reset that loses custody information must fence the affected paths and
retain both extents until ownership is reconstructed. Otherwise keep
them quarantined. Full power loss and persistent memory are outside this
RAM model.

### Revocation and failures

| Ordering | Proposed result |
| --- | --- |
| Revoked before close | Reject admission and release any private reservation after safe cleanup |
| Revoked during copy or ordered immediately before publish | Abort publication. Discard the candidate safely. Preserve revocation |
| Publication ordered first | B remains authoritative. Apply revocation there, deny later access and continue cleanup |
| No revocation | Publish only a verified image and a fresh placement version |
| Missing fence, reset evidence or invalidation | Keep affected resources unavailable. Report containment separately from success or safe abort |

Proposed diagnostic categories are unsupported, ineligible, busy, no
space, no credit, stale authority, version exhausted, copy failed and
quarantined. Numeric ISA encodings remain undecided. A quarantined attempt
still owns resources. Its status cannot count as a completed cleanup.

## First race result

The [checker](../scripts/check-migration-state.py) explores every reachable
state in a small admission model. Each port can hold one write to a shared
representative byte. A write takes effect at retirement or is cancelled
without effect. The state records both true custody and the mover's view.
Capture freezes a separate baseline. The search checks for an uncounted
holder at capture and for a later change to the byte.

| Model | States | Labeled edges | Result |
| --- | ---: | ---: | --- |
| Atomic close and census | 27 | 75 | No missed holder or late change. Both writer values can reach the baseline |
| Census before closing the gate | 86 | 281 | A missed holder in four steps and a changed baseline in five |

Shortest failing trace in the deliberately faulty model, using a CPU
write. The DMA port can participate in the same race.

| Step | Event | Actual holders | Mover sees | Live byte | Baseline |
| ---: | --- | --- | --- | ---: | --- |
| 1 | Census while still open | None | None | 0 | Unset |
| 2 | Admit CPU | CPU | None | 0 | Unset |
| 3 | Close | CPU | None | 0 | Unset |
| 4 | Capture | CPU | None | 0 | 0 |
| 5 | CPU writes and fences | None | None | 1 | 0 |

The requirement is a single observable ordering point. Hardware may use
multiple cycles if admission cannot slip past the census. This trace is
a model counterexample, separate from the [reference device results](device-placement.md).

## Replay the race in the Kleis Graph Editor

The [saved Petri net](../theories/graph-editor/fm10_race.kleis) illustrates
two schedules from the admission model. Read each row from left to right.
The circles are states, the bars are events and the single token tracks
the selected trace. A **pin** records an accepted request that may still
affect memory. A **fence** confirms that its last effect has finished.

[![Kleis Graph Editor with the split census above and atomic closure below](../docs/images/fm10-race.png)](../docs/images/fm10-race.png)

**Upper path · missed write.** The mover counts zero holders at
`census`. A CPU write enters while the gate is still open. The mover
closes the gate without recounting, captures byte 0 and misses the
write of 1. At S9 the source holds 1 and the copy still holds 0.

**Lower path · write preserved.** The CPU acquires a pin first.
`close_count` closes the gate and records the pin together. The mover
waits for `write_fence` before taking its snapshot. At S8 the baseline
includes the write of 1.

| S9 · Split census | S8 · Atomic closure |
| --- | --- |
| [![Explorer showing the five-step path to stale_copy](../docs/images/fm10-stale.png)](../docs/images/fm10-stale.png) | [![Explorer showing write_fence before copy and baseline_1](../docs/images/fm10-valid.png)](../docs/images/fm10-valid.png) |

To reproduce the screenshots in Kleis revision `6a94dff1`, follow these steps.

1. Put a copy of the linked net under `examples/petri-nets/graph-editor/`
   in the editor's serving directory. Open the Petri editor, choose **Load**
   and select `fm10_race`. Enable **Show component IDs** and choose **Fit**.
2. Choose **Simulate → Explore from start** with the state limit at 256.
   Follow `census → admit_cpu → close → capture → late_write`.
3. Return to S0 in **Reachable state**. Follow
   `accept_cpu → close_count → write_fence → copy`.
   Inspect the outcome before choosing either observer transition.
   The explorer selection is independent of the live simulation marker.

The editor completed the replay with **11 states, 11 edges, one terminal,
zero deadlocks and no cycles**. Both observer transitions merge at S10.
The bad trace can reach that terminal too. Completion says nothing about
whether the byte was preserved. The 27-state and 86-state searches above
include other schedules and both requesters. The [FM11 net](migration-admission.md) models
concurrent resource ownership explicitly.

## Reproduce and interpret

From the repository root with Kleis and Z3 available, run

```sh
python3 -B scripts/check-migration-state.py
python3 -B scripts/check-fabric-migration.py
python3 -B scripts/check-fabric-placement.py
```

The [FM10 theory](../theories/fabric_migration_state.kleis) passed 14
obligations. All six [false claims](../theories/fabric_migration_state_false_witnesses.kleis)
were disproved. The checker compared 66 distinct Kleis expressions with
expected results and caught 12 deliberate rule changes. The earlier
placement and control checks also passed.

The search is in Python. It cross-checks individual Kleis predicates,
not an equivalence proof of entire transition systems. The admission
model abstracts partial work into a held slot, uses representative bytes,
and does not simulate physical copies. The revocation cuts, credit,
tag and identity predicates are separate projections. FM14 must prove
their composition, tag provenance, prefix correctness and preservation
over repeated attempts. No unconditional liveness claim follows.

**FM11 handoff.** Represent gate ownership, reservation, CPU and DMA pins,
caller credits and the completion path as independent Petri net resources.
Reproduce the split-census witness, then show the corrected net excludes
it. Distinguish physical retirement from a software reply. Include a
stalled device and record what resource permits recovery.

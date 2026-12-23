# FM15 · Bounded progress and adversarial checks

**After closure**, the single-object controller reaches notification
within 17 further effective events under the response and scheduling
assumptions below. There is no bound on elapsed time. A device that never
responds can prevent completion. A separate two-mover check also requires
rotating grants to exclude starvation.

**Before closure**, a silent DMA writer exposes an availability gap.
The shortest witness has only two accepted events.

```text
issue_dma → revoke → delay forever
```

## The stranded pin

Start with an open gate, a live grant and two free slots. DMA takes its
slot. Revocation prevents new issues and also prevents the mover from
closing the gate. Now suppress the device's reply, cancellation and final
fence. Independent isolation is still available in principle, but event 9
requires phase 9. Entering that phase requires a drain timeout **after**
closure. No accepted event remains. A silent CPU with no final evidence
also leaves an outstanding pin after revocation.

```mermaid
flowchart LR
    P[Retire DMA pin] --> I[Independent isolation]
    I --> Q[Drain quarantine]
    Q --> C[Close admission]
    C --> G[Live grant already revoked]
```

This is a retained resource outside an admitted migration. It cannot be
counted as quiescent idle or repaired by treating revocation as a fence.
The [FM11 isolation experiment](migration-recovery.md) starts with a
closed attempt. It does not give the controller authority to isolate a
revoked open object. The result concerns the experimental model.

**Proposed next investigation.** Give trusted teardown its own route to
freeze an object and retire pins, independent of the caller's grant.
Keep admission closed, require lifetime- and ticket-scoped evidence for
every outstanding effect and prohibit publication or renewed user authority.
Decide how teardown obtains independent queue credit and handles CPU pins.
Retain the two-event witness against the old model and test the candidate
against FM14 before changing the contract. No such route is assumed here.

The [teardown analysis and FM15.01–07 plan](teardown.md) covers independent
retirement authority, generation changes and recovery after revocation.

## Reproduce

```sh
python3 -B scripts/check-migration-protocol.py
```

The [checker](../scripts/check-migration-protocol.py) compares its results
to [saved evidence](migration-protocol.json). Review changed witnesses
before using `--write` to refresh the file. The runner rejects truncation,
missing action coverage, mismatched successors, unknown solver verdicts,
lost counterexamples and changes to the recorded results.

| Single-object search | Result |
| --- | ---: |
| Marking limit | 512 |
| Reachable markings | 102 |
| Active after close | 84 |
| Effective edges | 292 |
| Action variants per marking | 31 |
| Kleis comparisons | 3,162 |
| Active markings requiring external service for guaranteed progress | 42 |
| Active dead ends with all responders available | 0 |

### Mapping to FM14

The one-safe net starts with seven tokens. Each resource has one marked
alternative. Its stable IDs are in `GROUPS` and the initial marking in
`START`. Phase, CPU and DMA status, prefix, CPU and DMA receipts and
grant map to `p,c,d,k,h,j,live`. Read arcs preserve tokens. Unit firing
uses the [same duplication check](../scripts/check_entry_net.py) as SH03
and SH04. Breadth-first search runs without observer edges. The open,
revoked, pin-free marking is the only healthy dead end. Successful and
aborted notifications return to open and permit repeated moves if live.

The checker instantiates all 29 opcodes. It splits prefix reports into
four and eight bytes, and rejection into failed validation or a revoked
grant with otherwise valid evidence. It covers two orders of invalidation,
faults, rollback and a late fence. For every marking, each absent label
must fail `fi_enabled`. Each present label must match the complete
`fi_step` successor, including metadata, counter increments and orientation,
before canonicalization. The equations uniquely determine the successor.

The representative has object 1, generation 2, epoch 7, attempt and
ticket counters 1, offset 7 and tagged source byte 42 before source
scrub. Port finals have no effect. Physical sides and fresh counters
are renamed between steps. Delay changes no field and is excluded from
the effective edge count. This checks a finite control projection with
available IDs. It does not establish a reduction for arbitrary messages,
counter exhaustion, data, cell sizes or holder counts. See the
[FM14 proofs](migration-invariants.md) for those separate safety bounds.

## Why a pending move progresses conditionally

For the admitted suffix the checker recursively assigns height zero at
open and one plus the maximum successor height elsewhere. It rejects
any effective cycle before assuming fairness. Thus every infinite wait
after close must eventually repeat delay at one marking. At every active
marking at least one service class is enabled. Weak fairness means that a
continuously enabled class eventually performs **one** of its alternatives.

| Class | Assumption |
| --- | --- |
| Controller | Schedule capture, rollback, copy dispatch or refusal, publication decision, scrub authorization and notification |
| Deadline | A stalled drain or copy eventually times out |
| CPU final | Reply or confirmed cancellation, then a final fence if still held |
| DMA final or isolation | Normal retirement or independent isolation in drain quarantine |
| Engine fence | A timed-out engine eventually settles every outstanding write |
| CPU and DMA invalidations | Each recipient independently confirms retirement of stale translations |
| Scrub confirmation | The scrubber confirms completion for the obsolete side |

Requests, faults, revocation, copy progress and successful engine
completion need no fairness guarantee. Timeout provides an alternative
to normal copy completion. The evidence records a shortest prefix and
repeating delay for each of the eight class assumptions removed in turn.
It also removes external responders from the start, separately from finite
delay. Silent DMA alone permits progress **after closure** if independent
isolation works. If that recovery path needs the frozen object's stack,
the following dependency cycle prevents even a willing responder from acting.

```mermaid
flowchart LR
    D[Drain] --> R[DMA retirement] --> I[Isolation service]
    I --> S[Frozen stack] --> D
```

| Missing return capacity | Independent return capacity |
| --- | --- |
| ![FM11 recovery blocked despite evidence](../docs/images/fm11r-blocked.png) | ![FM11 recovery can consume evidence](../docs/images/fm11r-safe.png) |

These [FM11 views](migration-recovery.md) illustrate another dependency
of the external service assumptions. They show the completion queue,
which is abstracted out of the single-object net.

## Repeated requests and adversarial tests

The separate [FM13 composition](migration-contention.md) uses two movers,
one engine and a shared return slot. Tarjan's algorithm checks each victim
separately under weak mover fairness. An unserved mover can be disabled
briefly on each repetition. An occasional enabled exit is insufficient.

| Destination slots | Rotation | States | Starvation components per victim |
| ---: | --- | ---: | ---: |
| 1 | Off | 447 | 1 |
| 1 | On | 606 | 0 |
| 2 | Off | 4,164 | 7 |
| 2 | On | 9,896 | 0 |

With rotation, a grant passes its resource's turn to the peer. For a
continuously requesting peer at most one competing grant can pass before
the next contested opportunity. The recorded prefixes and cycles without
rotation include a return-slot starvation case after admission. This
composition has its own abstractions. It is not a two-object refinement
proof of the FM14 relation.

The checker requires explicit Kleis disproofs for early pin release,
skipped tags, missing invalidation, reused epoch and premature scrubbing.
It also tests a frozen-stack dependency, multiple initially marked
resources, explicit terminal sets, recurrence, token duplication, missing
service, unfair delay and an injected active cycle. Controller reset,
hardware fidelity and unrestricted progress remain open.

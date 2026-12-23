# FM14.01 · One migration state and its legal steps

The [Kleis relation](../theories/fabric_migration_invariants.kleis) connects
the [admission](migration-admission.md), [recovery](migration-recovery.md)
and [publication](migration-publish.md) experiments. Its unit of reasoning
is one accepted event on one object. It specifies **what changes and what
must stay unchanged**. FM14.02 below checks the first inductive
property over that relation.

## How to read a trace

Choose immutable parameters once, require `fi_initial` on the first state,
then require `fi_step` on every consecutive pair using the same object,
generation and byte offset. `fi_enabled` tests an event before checking
the proposed successor. A refused or stale event leaves the machine alone
and contributes no accepted step. A standalone call to `fi_step` does
not establish that the predecessor is reachable.

The immutable configuration fixes an ordinary movable RAM object, its
lifetime generation and guest base, physical extents A and B, and one
unrelated allocation U. Each span has eight bytes. Exclusive ends must
fit in unsigned 64 bits. The three physical spans must be disjoint.
The model observes one byte at offset i within a single protected cell.
The other seven bytes start initialized. A set tag refers to one fixed
trusted descriptor. Bounds and provenance are parameters of this
abstraction, with no operation to manufacture or replace the descriptor.

| Mutable fields in argument order | Meaning |
| --- | --- |
| `p r e m live` | Phase, source orientation, placement epoch, last attempt number and live grant |
| `c ct d dt` | CPU and DMA status and last issued ticket per port. Status 0 means idle, 1 pinned and 2 replied but still pinned |
| `k h j` | Contiguous copy prefix and CPU and DMA invalidation acknowledgements |
| `x xi xt` | Source byte, initialization and tag |
| `y yi yt` | Candidate byte, initialization and tag |

A legal start is idle with an empty candidate, zero prefix, no pending
requests or acknowledgements, and no tag on uninitialized data. Either
orientation, either grant value and any valid counter history are allowed.
Zero is the initial ticket sentinel. Counters never wrap. An exhausted
history is legal even though the next operation may have to be refused.

The per-port operation is a scalar store to i. A pin implicitly holds
the current object, generation and epoch until final retirement. The
effect appears on retirement, including after revocation. A write updates
the byte, sets initialization and clears the tag. Cancellation certifies
no effect. A reply alone does none of these things.

## Phases and resource ownership

| Phase | What the controller holds or awaits |
| --- | --- |
| 0 | Open to authorized requests. Only the source is live |
| 1 / 9 | Draining / drain timed out. The candidate is reserved / quarantined |
| 11 | Drained source frozen. No copy issued yet |
| 2 / 10 | Copy accepted / timed out. Both retain the engine until fenced |
| 3 | Complete fenced image awaiting the publication decision |
| 4 / 12 | Published / contained. The candidate is live and the old source remains charged |
| 5 / 6 | Scrub old source after publication / private candidate on rollback |
| 7 / 8 | Success / abort awaiting one notification. The obsolete extent is free |

`fi_binding` selects the authoritative base. `fi_extent` returns free (0),
live (1), reserved (2), quarantine (3) or scrubbing (4) for either logical
role. `fi_gate`, `fi_credit`, `fi_engine`, `fi_recovery` and `fi_outcome`
are derived observations. Deriving them prevents a transition from
silently choosing a conflicting second value. An implementation with
separate registers will need to show how those registers agree.

## Event interface

The event tuple is `op so sg se t z ok`. Object and generation must
match. The captured epoch must match except for revocation, which follows
the object across relocation. The opcode identifies the port or mover.
The ticket belongs to that namespace. The last two fields carry the
action-specific payload and trusted evidence.

| Opcodes | Accepted action |
| --- | --- |
| 1 / 2 | Issue CPU / DMA with the next ticket while open and authorized |
| 3 / 4 | Record a matching reply. Keep the pin |
| 5 / 6 | Record final CPU / DMA evidence. Payload −1 means no effect, otherwise a byte |
| 7 / 8 / 9 | Confirm no-effect cancellation for the CPU / DMA, or certify DMA isolation in drain quarantine |
| 10 | Reserve destination and cleanup service and close admission atomically. Preserve the exact holder set |
| 11 / 12 / 13 | Capture after both slots empty, time out drain, or abort after late drain |
| 14 / 15 | Accept the copy or abandon it before issue |
| 16 | Report a strictly larger contiguous prefix up to eight, including outstanding progress after timeout |
| 17 / 18 / 19 / 20 | Final successful fence, fenced failure, copy timeout, or late fence forcing rollback |
| 21 / 22 | Publish with a fresh epoch and matching evidence, or reject at the same decision point |
| 23 / 24 / 25 | Record one invalidation acknowledgement per recipient, or enter post-publication containment |
| 26 / 27 / 28 | Establish custody and both acknowledgements before old-source scrub, finish scrub, notify and reopen |
| 29 | Revoke the live grant without changing placement |

**The A → B → A test matters.** The example starts at epoch 7. Publication
moves to B at 8. A fault sends cleanup through containment. Notification
rotates logical roles without changing the binding again. A second move
returns to A at 9. An old request for epoch 7 must still fail despite the
matching address. Attempt numbers and port high-water tickets survive
notification independently.

## Verification

Run from the repository root with the corrected Kleis CLI on PATH.

```sh
python3 -B scripts/check-migration-invariants.py
```

The [checker](../scripts/check-migration-invariants.py) first probes the
last legal increment and exhaustion to detect the [FM12 evaluator
issue](migration-publish.md#kleis-issue-at-the-last-legal-increment).
It checks eight named obligations, requires seven actual counterexamples
to [false claims](../theories/fabric_migration_invariants_false_witnesses.kleis)
and replays 558 generated probes. These include all 29 actions, every
phase projection, all eight offsets at each nonempty prefix, both
acknowledgement orders, revocation on either side of publication,
and one corrupted successor per mutable field at closure.

**Proof boundary.** These traces and selected quantified lemmas establish
the vocabulary and test the relation. They do not by themselves prove inductive safety.
The model abstracts queued writes into a pin and final visible effect,
publication into one atomic action, image validation into trusted evidence,
and completion delivery into an accepted event. The [FM13 arbitration
model](migration-contention.md) separately checks contention. This
relation alone cannot establish arbitrary-length copy fidelity, hardware
reset coverage, multi-object allocation safety or implementation refinement.

## FM14.02 · Exclusive ownership and physical extent safety

**Result.** For every finite execution starting at `fi_initial` and
following `fi_step` with fixed configuration, exactly one of A and B is
live. Its base agrees with Fabric. Neither the active allocation nor U
shares a byte with the spare. Storage becomes free only after confirmed
scrubbing. A timeout by itself never releases an extent.

The [ownership theory](../theories/fabric_migration_ownership.kleis)
imports the original transition relation. It does not change the guards.
The configuration is fixed by the caller across the trace. A, B and U
are symbolic, disjoint eight-byte physical spans with representable
exclusive ends. These are preconditions on the allocator. The proof
allows either physical order, adjacency and repeated moves.

### Why physical sides matter

Take a successful A → B move starting with A live. The first column is
the phase after each event. Entries describe physical storage throughout.

| Phase | A | B | Fabric binding |
| --- | --- | --- | --- |
| 0 · Initial | Live | Free | A |
| 1 · Close | Live | Reserved | A |
| 3 · Fenced image | Live | Reserved | A |
| 4 · Publish | Reserved | Live | B |
| 12 · Post-publication fault | Quarantined | Live | B |
| 5 · Both invalidations and custody confirmed | Scrubbing | Live | B |
| 7 · Scrub confirmed | Free | Live | B |
| 0 · Notify | Free | Live | B |

Notification changes the meaning of the logical source. Comparing logical
roles across that step would make B appear to change owners a second time.
`own_side` tracks a fixed physical side through the exchange. On rollback
the candidate instead passes through phase 6 (scrubbing) and phase 8
(free), while the original source stays live.

### When can A be reused?

In the [FM12 publication net](migration-publish.md), [S5](../docs/images/fm12-decision.png)
still has `owner_A` and a private copy in B. After publication B is live,
but A must wait for both invalidations before scrubbing can begin.

| S7 · Published, both acknowledgements pending | S12 · Both acknowledged, scrub enabled |
| --- | --- |
| ![B owns the object while CPU and DMA invalidations are pending](../docs/images/fm1402-after.png) | ![CPU and DMA are clear and scrub_A is available](../docs/images/fm1402-clear.png) |

The outcome depends on which side of publication the move reaches.
On the rollback path a timeout leaves B in custody until a late fence arrives.

| S16 · Commit after scrubbing A | S6 · Abort after fencing and scrubbing B |
| --- | --- |
| ![B remains live after scrub_A](../docs/images/fm1402-commit.png) | ![A remains live after copy timeout, late fence and scrub_B](../docs/images/fm1402-abort.png) |

These Kleis Graph Editor screenshots illustrate one move. The S numbers
identify FM12 explorer states and differ from the FM14 phases above.
FM12 combines scrub authorization and completion in one transition.
FM14 separates them so the proof can check what permits reuse.

### Induction and observable consequences

| Obligation | Evidence |
| --- | --- |
| MO01 · Initiation | Every legal start satisfies the ownership invariant, including a clean spare. |
| MO02 · Preservation | For arbitrary predecessor, event, successor and physical side, `own_inv ∧ fi_step` implies the successor invariant and `own_edge`. |
| MO03 · Geometry | All three exclusive ends fit in 64 bits. No physical address belongs to two spans. |
| MO04 · Unique binding | Exactly one physical side is live and its base matches the active binding in either orientation. |
| MO05 · Address safety | Every selected binding byte fits and lies outside U. |
| MO06 · Free image | Free storage has a zero tracked byte and clear initialization and tag bits. Engine custody and recovery retain both extents. |
| MO07 · Scrub authorization | Scrubbing the old source requires both port slots idle, both acknowledgements and no engine custody. |
| MO08 · Reuse | An arbitrary byte in a free extent cannot alias the binding or U. |

MO01 and MO02 give induction over execution length. MO02 quantifies the
opcode and all 18 fields on both sides of the step. It covers all accepted
events without enumerating a fixed number of retries. A rejected event
that leaves state unchanged trivially preserves the invariant. MO03
uses the immutable configuration. MO04–MO08 use the resulting layout,
phase range or invariant to obtain allocator-facing guarantees.

The crucial distinction is between a property of a state and a property
of a change. A clean spare in every snapshot alone would allow a trace
to skip scrub. `own_edge` also requires a newly free side to have been
scrubbing immediately before event 27 with positive evidence. Only event
10 can acquire the spare and only event 21 can change the live side.
A copy engine may relinquish custody only on a confirmed final event.

### Regression evidence and scope

Run `python3 -B scripts/check-migration-invariants.py` from the repository
root. In addition to the FM14.01 checks, the runner requires eight proofs,
a concrete satisfying premise for every one of the 29 action codes, nine
explicit Z3 disproofs of unsafe claims and 80 layout probes. It changes
one rule at a time in temporary copies. All 13 mutations must invalidate
their designated theorem. A timeout, unknown result or parse failure
cannot count as a detected defect.

This establishes ownership for the abstract single-object profile. It
assumes valid hardware evidence, atomic publication, a fixed unrelated
allocation and one tracked cell. It does not prove the allocator always
chooses a legal layout, that a device tells the truth about its fence,
or that every hardware write to a larger object is accounted for.
FM14.03 below establishes how admission, pin identity and retirement
justify the idle-slot conditions used here.

## FM14.03 · Admission, pin identity and retirement

**Result.** Every admitted CPU or DMA store stays bound to the same
physical source and epoch through retirement. Closing admission freezes
the set of outstanding writers. A reply changes status but leaves the
writer pinned. Timeout and grant revocation cannot remove a writer.

The [pin theory](../theories/fabric_migration_pins.kleis) checks the
unchanged FM14.01 relation. It counts a store as visible on its final
event. A confirmed cancellation has no effect. A DMA isolation fence
in quarantine may report a final byte even if the DMA reply never came.

### Why the port belongs in the identity

Consider two simultaneous stores with ticket 1. Both have the same
object, generation and placement epoch. The opcode identifies the port.
A DMA fence can release only the DMA slot, even when the CPU is waiting
on the same number. Here is one replay from the regression suite.

| Event | CPU | DMA | Source byte | Can cleanup start? |
| --- | --- | --- | --- | --- |
| Admit both and close | Pinned | Pinned | 42 | No |
| Both reply, grant revoked, drain times out | Replied | Replied | 42 | No |
| DMA isolation confirms a write of zero | Replied | Idle | 0 | No |
| CPU fence confirms no effect | Idle | Idle | 0 | Yes, rollback only |

The [FM11 explorer](migration-admission.md) illustrates the two ends
of the drain. Its graph abstracts away numeric tickets and revocation.
The table exercises those details directly against `fi_step`.

| Both pins survive closure | Quarantine permits abort after drain |
| --- | --- |
| ![FM11 with both port slots held](../docs/images/fm11-pins.png) | ![FM11 with both slots idle before abort](../docs/images/fm11-abort.png) |

### Inductive argument

| Obligation | Guarantee |
| --- | --- |
| MPin01 | Every legal start has idle slots and bounded counters. |
| MPin02 | Every accepted action preserves the slot invariant and implements the specified transition for each port. Ordinary events match object, generation and epoch. Only an idle port with an open gate and a live grant may issue the next ticket. |
| MPin03 | If either endpoint of a step has a pin, orientation and epoch stay fixed and the binding remains on the source. This includes the issue and final edges. |
| MPin04 | Only a final ordinary write can change the source byte, set its initialization bit and clear its tag on a port event. The candidate stays unchanged. |
| MPin05 | Closure and timeout retain custody. Capture, drained abort and publication require idle ports. Only notification can reopen the phase and revocation persists. |
| MPin06 | A pin resolves to the live source at a representable byte address outside U. MO03 and MO04 supply separation and uniqueness. |
| MPin07 | A retired ticket stays retired on that port across every subsequent edge. |

A ticket is past if it is below the high-water mark, or equal to the
mark with an idle slot. Retirement establishes this predicate. A later
issue strictly increases the mark, and other events preserve it.
MPin02 supplies the per-port step used in MPin07. Together they exclude
a second retirement even after A → B → A. At the maximum ticket, the
last request can retire but the port cannot issue again.

### Verification and limits

Run `python3 -B scripts/check-migration-invariants.py`. The runner checks
all seven proofs, exercises their transition premise for all 29 actions
and requires Z3 to disprove the designated obligation for each of 21
mutations. Replay tests change one identity field at a time, exercise
both ports at counter exhaustion and check duplicate messages.

This covers one outstanding store per port, one tracked byte and a fixed
object generation. It assumes truthful port attribution, trusted final
evidence and atomic steps. A device that labels a CPU message as a valid
DMA event violates that interface. Neither eventual retirement nor
hardware enforcement follows from this safety proof. FM14.04 addresses
copy fidelity after drain.

## FM14.04 · Copy fidelity and protected metadata

**Result.** At publication, the candidate matches the drained source
at every modeled offset, including its initialization bit and the
protected cell's tag. The [copy theory](../theories/fabric_migration_copy.kleis)
derives equality from the updates in `fi_step`. It never interprets the
publication evidence bit as an equation between the two images.

### When may a tag cross?

Take a tagged eight-byte cell and watch byte 2, initially 203 in the
source. A cumulative report of 3 covers offsets 0 through 2. The payload
and initialization bit at offset 2 have arrived, but copying the tag
now would give a partially copied cell the authority of a complete one.

| Reported prefix | Candidate byte 2 | Initialized | Cell tag | May publish? |
| --- | --- | --- | --- | --- |
| 0 | 0 | No | No | No |
| 3 | 203 | Yes | No | No |
| 7 | 203 | Yes | No | No |
| 8, still in engine custody | 203 | Yes | Yes | No |
| 8, successfully fenced | 203 | Yes | Yes | Only after revalidation |

A source byte with payload 203 and a clear initialization bit keeps
both values. A complete untagged source never gains a tag. After a
timeout, even a report of 8 followed by a late fence leads to rollback.

| Timeout with private candidate | Successful fence and verification |
| --- | --- |
| ![FM12 timeout awaiting a late fence](../docs/images/fm12-timeout.png) | ![FM12 decision with A live and B still private](../docs/images/fm12-decision.png) |

These [FM12 explorer views](migration-publish.md) show the control
decisions. The byte and tag equations are checked separately in Kleis.

### How the proof connects capture to notification

| Obligation | Guarantee |
| --- | --- |
| MC01 | Every legal start has a valid source and an empty, clean candidate. |
| MC02 | All accepted steps preserve the phase, prefix and image constraints. After scrub only the obsolete side must be clean. |
| MC03 | Only an engine report can advance the prefix. Reports strictly advance within eight bytes. Notification resets the count. |
| MC04 | A successful full fence is the only entry to phase 3. Publication requires that phase, live authority and positive evidence. The candidate agrees with the source before and after the switch. |
| MC05 | Every migration event preserves the active payload, initialization and tag across the edge, including rollback, old-source scrub and role exchange. |
| MC06 | For any legal span and nonempty chunk, the start, exclusive end and last byte fit in unsigned 64-bit arithmetic. |
| MC07 | Extending any consistent prefix to a larger one preserves the per-offset equation, including jumps over intermediate reports. |

MC01 and MC02 give induction over accepted events. For arbitrary offset
`i`, the candidate carries the source byte and initialization when
`i < k` and stays clean elsewhere. Its tag is exactly `k = 8 ∧ source_tag`
until scrub. MPin02 and MPin05 exclude ordinary writers after capture
until reopening. MC05 therefore carries the drained value across the
whole move, ruling out a simultaneous change of both images that an
equality check alone would miss.

At the upper boundary, a base of `2^64 − 9` permits an eight-byte
extent. Its exclusive end is `2^64 − 1` and the last byte is one less.
A base one byte higher fails the representable-exclusive-end contract.

### Verification and limits

Run `python3 -B scripts/check-migration-invariants.py`. The checker
exercises all 29 actions with the image invariant. It checks 384 reports
(8 offsets × 8 prefix lengths × 3 legal initialization/tag combinations
× 2 engine phases), four boundary probes and 18 mutations. Each mutation
must produce a Z3 counterexample to its designated proof.

The model assumes cumulative contiguous reports, trustworthy fences
and a single fixed descriptor represented by its tag. It observes one
arbitrary byte of one eight-byte cell and assumes the other bytes are
initialized. General multi-cell copies, descriptor contents, sparse
writes, hardware memory ordering and implementation refinement remain
open. MC06 generalizes only the address arithmetic.

## FM14.05 · Identity, rights and guest addresses

**Result.** A move preserves the logical address of each modeled byte.
Only publication changes its physical translation and advances the
placement epoch. Revocation follows the object across moves. Cleanup
can finish after revocation without restoring access.

The [identity theory](../theories/fabric_migration_identity.kleis)
checks the original transition relation. Object ID, lifetime generation
and guest base are fixed for a trace. The proof checks accepted events
against that identity. Rights in this profile consist of one live grant.

### Why the attempt and epoch are separate

Consider object 1, generation 2, guest base 512, byte offset 7. Suppose
A starts at 0 and B at 8. The logical address remains 519 throughout.
The physical column describes the active binding even while gated.

| Point in the trace | Attempt | Epoch | Physical byte |
| --- | ---: | ---: | ---: |
| Start at A | 0 | 7 | 7 |
| Roll back a failed copy | 1 | 7 | 7 |
| Retry from A | 2 | 7 | 7 |
| Publish B | 2 | 8 | 15 |
| Notify and reopen | 2 | 8 | 15 |
| Publish A on the return move | 3 | 9 | 7 |

A delayed engine completion from attempt 1 has the right epoch during
the retry. Matching the attempt excludes it. After the return move,
an old request for physical byte 7 can have the right address but the
wrong epoch. Matching the epoch excludes it. FM14.03 independently
checks port tickets, including reuse of a slot without a move.

Revocation is different. A revoke issued at epoch 7 for this object
and generation still applies at epoch 9 if the grant remains live.
It cannot revoke a different generation. If revocation wins before
the [publication decision](../docs/images/fm12-decision.png), only
rollback remains. If publication wins first, the new binding stays
authoritative and [invalidation continues](../docs/images/fm1402-after.png).
Notification cannot restore the revoked grant.

### Proof obligations

| Obligation | Guarantee |
| --- | --- |
| MID01 | Legal starts include bounded imported counter history and no receipts. |
| MID02 | Every step preserves the invariant. All events match object and generation. Placement-dependent events match the current epoch. Actions 11–28 also match the nonzero attempt. |
| MID03 | Only revocation can clear the grant. No event restores it. Issue, closure and publication require live authority. |
| MID04 | Only closure increments the attempt. Only publication increments the epoch. Both stop at the unsigned 64-bit maximum. |
| MID05 | Translating guest address `v+i` preserves offset `i` and yields a representable physical byte. Its address changes exactly on publication. |
| MID06 | Each port supplies at most one trusted invalidation receipt per publication. Containment retains receipts and notification clears them. |
| MID07 | A matching live generation accepts revocation independently of epoch, attempt and phase. |
| MID08 | At a matching decision the guards select exactly one of publication and rollback, including on exhaustion or lost authority. |

MID01 and MID02 establish induction. MID04 makes older epochs and
attempts permanently stale once a larger value is reached. At maximum
attempt, ordinary access can still proceed under a live grant. At
maximum epoch a staged move can still roll back. Neither case requires
counter reuse.

### Verification and scope

Run `python3 -B scripts/check-migration-invariants.py`. The checker
supplies witnesses for all 29 actions, tests 416 translations across
13 phases, two orientations, two guest bases and eight offsets, and
requires 19 injected faults to disprove their designated obligations.
The shared replays include stale completions after rollback, revocation
after a round trip, receipt replay during containment and simultaneous
exhaustion of both counters.

This proves safety for one fixed lifetime and a Boolean grant. Object
destruction and recreation, permission masks, delegation, actual device
invalidation and hardware address translation remain outside the model.
The assumed atomic switch still needs implementation refinement.

## FM14.06 · Recovery ownership and outcome uniqueness

**Result.** Each active attempt has exactly one logical controller role.
A confirmed scrub produces one pending result. The controller can accept
a matching notification at most once, even if the grant is revoked while
the result is pending. A missing fence can keep an attempt in quarantine
indefinitely. Containment reports a wait, never success or safe abort.

The [outcome theory](../theories/fabric_migration_outcomes.kleis)
checks the unchanged FM14.01 relation. The roles below describe who
must act next on behalf of the controller. A device can still hold a
pin or the copy engine while recovery has that responsibility.

| Responsible role | Phases | Holds cleanup credit | Result |
| --- | --- | --- | --- |
| None | 0 | No | None |
| Mover | 1, 11, 2, 3, 4 | Yes | None |
| Recovery | 9, 10, 12 | Yes | None |
| Scrubber | 5, 6 | Yes | None |
| Notifier | 7, 8 | No | Commit in 7, abort in 8 |

### What a failure permits

| Failure | Evidence needed to leave containment | Permitted direction |
| --- | --- | --- |
| Drain timeout, phase 9 | Both port slots idle | Scrub the private candidate, then abort |
| Copy timeout, phase 10 | Trusted late engine fence | Scrub the private candidate, even if fully copied, then abort |
| Fault after publication, phase 12 | Both invalidations and trusted custody | Scrub the old source, then commit |

For example, let the CPU acknowledge before the fault. The controller
retains that receipt through containment. A duplicate CPU acknowledgement
cannot replace the missing DMA receipt. Revocation prevents future use
but cannot make the original source authoritative again.

| DMA receipt still missing | Both receipts present |
| --- | --- |
| ![Contained FM12 attempt waiting for DMA](../docs/images/fm12-delay.png) | ![FM12 forward recovery can now scrub the old source](../docs/images/fm12-recover.png) |

These [FM12 graph views](migration-publish.md) illustrate the forward
path. FM14 separates scrub authorization from confirmed completion.
The latter releases storage and records the result. Notification
consumes that result in a separate step.

### Proof obligations

| Obligation | Guarantee |
| --- | --- |
| MOut01 | A legal idle start has no outstanding duty or result. |
| MOut02 | Every accepted event preserves the role count, credit, recovery, publication and outcome projections. |
| MOut03 | Closure starts a fresh attempt. Only the two timeouts and a post-publication fault can transfer control to recovery. Each exit requires the corresponding evidence. |
| MOut04 | Only publication switches to the forward path. A rollback scrub cannot lead to success. |
| MOut05 | Credit release and creation of a result require confirmed scrub, idle writers and no engine custody. Old-source release also requires both invalidations. |
| MOut06 | The result persists until a notification matches object, generation, placement and attempt. Only that event closes the attempt. |
| MOut07 | Once consumed, the same attempt can never notify again. |
| MOut08 | The matching notification is enabled in either pending phase, including after revocation. |

For MOut07, fix any attempt ID. It is retired if it is below the
high-water mark, or equal to the mark while idle. Notification establishes
this predicate, every later step preserves it, and another notification
for that ID would require its negation. Imported history is retired
without assuming a prior message reached the caller.

The release argument composes with MO02 (newly free storage), MPin02
and MPin07 (writer retirement) and MID02–MID06 (stale events and
invalidation receipts). It relies on truthful physical fences and
invalidation evidence. Controller responsibility is derived from phase.
Independent concurrent hardware controllers, lost state during reset
and delivery to a real caller still require implementation evidence.

### Verification and next question

Run `python3 -B scripts/check-migration-invariants.py`. The runner checks
all 29 action premises, 52 role observations and 156 notification cases
across both grant values, ordinary and maximum attempt IDs, and adjacent
tickets. Twenty mutations must disprove their designated obligations.
Replays cover revocation before both kinds of notification, a repeated
abort at the same epoch and prohibited release during each quarantine.

**FM15 must check progress.** A unique enabled notification is useful
only if it can run. The [FM11 recovery experiment](migration-recovery.md)
already demonstrates why a blocked completion queue matters. The next
step is to distinguish internal waits from missing external evidence and
check fair executions for requests that remain pending forever.

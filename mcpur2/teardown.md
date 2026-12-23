# FM15 extension · Teardown after revocation

**Proposed contract for MCPUR2.** The kernel decides when an object
should be retired. Fabric owns the record of outstanding physical work.
Revoking the right to submit new work cannot cancel a write already in
flight. Recovery needs narrowly scoped authority that survives the loss
of the caller's grant.

## Why a separate path is needed

In the [FM15 witness](migration-progress.md#the-stranded-pin), DMA pins
an open object and the grant is revoked before migration closes admission.
A silent device leaves no ordinary completion. Migration requires a live
grant to close, and the only independent isolation event requires a
migration timeout. Requiring a move to clean up a revoked object leaves
the pin stranded. This is a model finding, not a demonstrated remote
vulnerability in the running system.

The proposed remedy is an independently authorized retirement operation.
It can freeze further submissions and initiate isolation without allocating
a migration destination, publishing a binding or restoring a grant.

## What triggers teardown?

| Event | Policy and required response |
| --- | --- |
| Normal exit or authorized destruction | Resolve ownership and shared references. Close the retiring lifetime and prefer normal drain. |
| Process or driver failure | A trusted supervisor takes responsibility for abandoned operations. A failed driver cannot attest its own isolation. |
| Capability withdrawal | Block the affected access. Revoking one borrower's permission alone does not authorize destroying a shared object. |
| Revoked object with outstanding work | Record pending cleanup atomically with denial of new submissions. The controller must be able to discover it even if the caller disappears. |
| Device timeout or removal | Quarantine affected work and request independent isolation. Neither a timer nor unplugging proves that downstream writes have settled. |
| Migration already active | Serialize with its recovery owner. Preserve the published side and avoid a second scrub or notification. FM15.07 defines the candidate handoff. |

A network disconnect may close a session and eventually release a last
reference. It supplies neither an object selector trusted by Fabric nor
permission to reset a device. A timeout during otherwise authorized use
can trigger diagnosis without granting authority to destroy the object.

## Authority boundary and ordering

1. Under the admission interlock, validate the lifetime and retirement
   decision, close every alias and retain the outstanding-operation records.
   A racing issue must either appear in the retained set or fail.
2. A trusted controller claims that specific retirement once. It can inspect
   custody metadata, request scoped isolation and submit evidence. It has
   no generic user-data read/write, grant minting, migration publication,
   arbitrary physical remapping or unconditional free operation.
3. Drain normally. On deadline keep the extent charged and enter quarantine.
   For each pin, accept only a matching final effect or trusted isolation
   covering blocked submissions, queued and posted operations, downstream
   effects and visibility. A CPU pin needs its own retirement evidence.
4. After all pins and translations are retired, require independent release
   authorization and confirmed scrubbing before reuse. A retained reference,
   missing evidence or uncertain reset history must prevent reclamation.
   Never allocate mandatory recovery resources from the object being frozen.

![FM11 waiting for independent final or isolation evidence](../docs/images/fm11r-wait.png)

This [FM11 screenshot](migration-recovery.md) starts after closure.
It illustrates the evidence requirement. The missing pre-close path
requires its own model.

### Generation changes are a separate obligation

At Anka revision `b1c0b09`, [Fabric::revoke](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L305-L317)
advances the generation and marks an eligible object revoked. The FM14
single-lifetime model instead clears a Boolean grant. Do not silently
treat these semantics as equivalent.

For example, an operation accepted at generation 17 can finish after
revocation advances the object to 18. Its completion may settle the
recorded generation-17 debt only. It must never authorize generation-18
access or discharge another request. Retain a protected record keyed by
object, original generation, placement epoch, physical extent identity,
port/device and ticket. Include pending effects, isolation scope, cleanup
owner and retirement identity. Keep it until trusted retirement, reject
replay and refuse unsafe counter reuse. A missing record is not proof
that the operation finished.

## Threats and containment

| Failure or abuse | Required protection |
| --- | --- |
| Forged teardown or confused driver | Authenticate the principal, check scope and require an independent Fabric decision. Never trust a user-supplied privilege flag. |
| False or replayed completion | Bind evidence to the exact outstanding work and trusted issuer. Consume it once. |
| Device writes after reset | Hold the physical extent until the whole path is fenced. Otherwise a delayed write could corrupt the next owner. |
| Shared device reset | Determine the actual isolation domain. Coordinate every affected user before a wider reset. |
| Repeated disconnects, crashes or destruction requests | Coalesce duplicates. Bound pins and queued teardown per domain. Apply admission backpressure and reserve independent recovery service. |
| Exhausted credits or frozen controller stack | Provide independent stack, queue, scheduling and evidence paths. Retain custody on failure. |

The primary externally induced risk is resource exhaustion through
ordinary workloads. Premature release could also compromise memory
integrity across domains. These are threat scenarios requiring tests.
No external interface should accept a raw teardown command.

Linux provides two useful comparisons. Its [DMA Engine guide](https://docs.kernel.org/driver-api/dmaengine/client.html)
requires synchronization after asynchronous termination before memory
reuse. [VFIO's isolation discussion](https://docs.kernel.org/driver-api/vfio.html)
explains why physical isolation can cover several devices. Anka's
implementation must establish its own hardware guarantees.

## Extended verification plan

| Step | Deliverable and acceptance evidence |
| --- | --- |
| FM15.01 | Define teardown authority and lifecycle. Replay the stranded pin, exercise ordinary drain and delayed isolation, and preserve the wait when evidence is absent. |
| FM15.02 | Track outstanding records through generation changes. Test late, stale, duplicate, cross-port and exhausted identities, including object recreation. |
| FM15.03 | Prove non-amplification. Reject wrong principal, object and scope. Check that no cleanup edge can grant access, publish a move or leak data. |
| FM15.04 | Prove isolation and reclamation ordering. Remove each fence condition, invalidation or scrub confirmation in turn and require a counterexample. |
| FM15.05 | Model adversarial churn, repeated requests, shared ownership and quotas. Check bounded retained work and service for unrelated domains. |
| FM15.06 | Check wait-for cycles, reserved capacity and fairness. Distinguish permanent external silence from internal deadlock. Retain shortest paths and starvation cycles. |
| FM15.07 | Compose with concurrent migration, reset, destruction and reuse. Check both orderings around publication, unique responsibility and one outcome per operation. |

Retain the original FM15 witness as a control. Recheck FM14 safety when
the relation changes. Promotion to FM16 needs an explicit mapping from
these abstractions to the implementation and a list of remaining hardware
assumptions.

## FM15.01 · Independent teardown lifecycle

**Candidate result.** The original `issue_dma → revoke` witness can
proceed without a migration or a restored grant when an independent
isolation witness is available. Without a final event or isolation
evidence the DMA pin stays quarantined. A CPU pin can independently
prevent reclamation.

The [Kleis theory](../theories/teardown_lifecycle.kleis) covers one
object outside migration with one CPU and one DMA slot. Revocation here
means a trusted decision to retire this lifetime. It closes admission
and records pending cleanup in a single step, retaining both pins.
Normal final events remain valid even if the controller has yet to claim
the work. This removes any dependency on a surviving user process.

| Opcode | Issuer and effect |
| --- | --- |
| 1, 2 | An authorized ordinary requester can pin a free CPU or DMA slot only while live. |
| 3 | Policy authority records the retirement decision and closes admission. |
| 4 | The scoped controller claims pending work once and starts draining. |
| 5 | A trusted deadline moves a nonempty drain to quarantine without releasing pins. |
| 6, 7 | A trusted final witness retires only the matching CPU or DMA pin. |
| 8 | Independent isolation evidence may settle the DMA pin in quarantine. |
| 9 | The controller requests scrub only after both slots are idle and release is authorized. |
| 10 | The scrubber confirms completion before reclamation. |

### Replay the stranded DMA request

[![Kleis editor showing normal completion, deadline and independent isolation branches](../docs/images/fm1501.png)](../docs/images/fm1501.png)

Load the [Petri net](../theories/graph-editor/teardown_lifecycle.kleis)
in the Kleis Graph Editor. The token starts just after issue and
revocation with no CPU pin. Follow `claim → deadline` to S4.

![S4 retains the pin and awaits either late completion or isolation](../docs/images/fm1501-wait.png)

With a silent device, take `isolate_dma → authorize → confirm` to
reach `released`. The upper branch illustrates ordinary completion
before the claim. Both routes reach the same quiet marking, so the
editor may display the shorter route even after clicking isolation.

At the 256-state limit the editor completed the search with eight
markings, ten edges, no cycles and one observed terminal. The final
`observe` edge belongs only to the editor. The graph offers all trusted
responses. Its zero deadlocks say nothing about a permanently absent
response. The checker separately suppresses final and isolation events.

### Reproduction and limits

Run both from the repository root.

```sh
python3 -B scripts/check-migration-protocol.py
python3 -B scripts/check-teardown-lifecycle.py
```

The first command preserves the original control and its counterexample.
The [second checker](../scripts/check-teardown-lifecycle.py) replays
the control, compares every directed editor edge to the DMA slice of an
independent oracle, and checks the full two-port model against Kleis.
The 17 reachable states give 17 validity checks and 5,712 event probes
across 12 opcodes, seven issuer values, matching or stale scope and both
evidence values. Nine mutations must disprove their designated theorems.
TD01–TD07 check initial state, closure, custody, issuer restrictions and
release. TD08 ensures that claim and isolation remain enabled under the
intended conditions.

The role, scope and evidence inputs are authenticated facts assumed by
this abstraction. The model does not implement authentication, prove
hardware fencing, represent separate old and new generations or account
for recovery resources. No existing Fabric, CPU or FM14 rule changed.
FM15.02 below replaces the abstract scope check for a single fixed placement.

## FM15.02 · Retirement identities across generation changes

**Result for the candidate model.** Revocation can advance the public
generation while leaving every admitted operation identifiable. A late
completion can settle its own outstanding pin exactly once. It cannot
retire a pin from another lifetime, even if the object ID, placement,
physical extent, port and numeric ticket all repeat.

The [identity theory](../theories/teardown_identity.kleis) adds a concrete
identity check before the FM15.01 transition. It keeps two generation
values. The public generation `v` follows revocation. The original
generation `g` stays in the protected record until reclamation and fresh
allocation. The pair `(object,g)` identifies the retirement. Each busy
port adds its placement epoch, physical extent identity, endpoint and
ticket. Control events use reserved port and ticket zero.

### Two equal tickets across three generations

| Step | Public generation | Retained generation | DMA slot |
| --- | ---: | ---: | --- |
| Admit work | 17 | 17 | Ticket 1 busy |
| Revoke and record cleanup | 18 | 17 | Ticket 1 still busy |
| Completion labeled 18 arrives | 18 | 17 | Rejected, still busy |
| Trusted final for 17 arrives | 18 | 17 | Idle, high-water mark 1 |
| Claim cleanup, authorize scrub and confirm | 18 | 17 | Idle, reclaimed |
| Allocator recreates the same ID | 19 | 19 | Idle, high-water mark 0 |
| Admit work again | 19 | 19 | Ticket 1 busy |
| Replay the old final for 17 | 19 | 19 | Rejected, still busy |

The same rules apply if the CPU and DMA both hold ticket 1. The opcode
selects the expected endpoint. The message must name that endpoint and
match its retained ticket. Issuance advances the port counter only when
idle. A final witness cannot authorize ordinary access. New work requires
the open phase and ordinary authorization.

### Exhaustion is an architectural decision

At Anka revision `b1c0b09`, [Generation::next](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/state.rs#L34-L40)
uses wrapping addition. The [allocator](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L227-L246)
normally assigns a fresh object ID with generation zero. FM15.02
deliberately exercises a stricter same-ID recreation scenario. It does
not establish a replay defect in the current allocator.

The candidate reserves a public generation for the revoked lifetime.
A separate allocator action (opcode 11, authenticated role 7) requires
confirmed reclamation, matching identity, positive allocation evidence
and a generation strictly above that reserved value. Only then may it
reset the two ticket counters. With `MAX = 2^64 − 1`:

- At `MAX − 2`, revoke advances to `MAX − 1` and recreation can use `MAX`.
- At `MAX − 1`, revoke advances to `MAX`. The allocator must retire this ID.
- At `MAX`, revoke closes admission and retains `MAX`. The closed phase
  must independently deny access. No new lifetime can reuse this ID.
- A port at its last ticket can retire that work but cannot issue again
  in the same lifetime. Exhaustion never blocks cleanup.

This proposed rule requires durable knowledge that an exhausted ID cannot
be reused. Reset behavior and storage for that information remain open.
The existing Anka implementation and FM14 model are unchanged.

### Evidence and limits

Run `python3 -B scripts/check-teardown-identity.py`. The
[checker](../scripts/check-teardown-identity.py) exercises all 11 actions,
614 probes and 16 mutations. For rejected messages it quantifies over
every possible successor. An incorrect update cannot masquerade as a
rejected event.

| Proof | Claim |
| --- | --- |
| TI01–02 | Legal initial histories and accepted steps keep the lifecycle and counters in bounds. |
| TI03–04 | Every message matches the retained scope. Outstanding identities survive revocation and unrelated actions. |
| TI05–06 | Retirement consumes the matching ticket. Once past, a ticket stays past across all future actions, including recreation. |
| TI07 | Only a fresh allocator decision after reclamation can reopen the object. Counters advance on issue and otherwise persist within a lifetime. |
| TI08 | Revocation and both original finals remain possible even at exhaustion. Comparing only with the public generation fails this check. |

For TI06, a ticket is past when its generation is older than the retained
generation, or when its number in that generation is below the port's
high-water mark or equal to an idle mark. TI05 establishes this fact on
retirement and TI06 preserves it by induction.

There is one endpoint per port and one outstanding operation per endpoint.
Placement stays fixed across these traces. The FM15.01 Petri net shows
the control path but does not encode these identity comparisons. Trusted
issuer authentication, physical fence validity, teardown resources and
composition with concurrent migration remain separate obligations.

## FM15.03 · Teardown authority and non-amplification

**Candidate result.** For the modeled interface, a recovery controller
can claim one pending retirement and request scrub for its own claim.
It cannot issue ordinary work, revoke an object, certify its own fence,
confirm scrub, publish a binding or allocate a replacement. No teardown
step can increase the modeled user's read or store rights.

The [authority theory](../theories/teardown_authority.kleis) refines the
[FM15.02 record](#fm1502--retirement-identities-across-generation-changes).
It adds a claimant, two user rights, an arbitrary private payload byte
and an explicit response. The existing transition relation is unchanged.

### Who actually holds the authority?

The authenticated channel supplies a principal. A protected credential
entry supplies its holder, one role and a scope covering the object,
original generation, placement epoch, extent and port. A request supplies
a separate message identity. Fabric compares all three against the
retained operation. Changing a credential while retaining a correct
message must fail just as changing the message must fail.

![FM15.01 explorer at S3 with only scrub authorization available](../docs/images/fm1503-quiet.png)

The lifecycle graph shows one structural choice at S3. Its token says
that both ports are quiet. The FM15.03 authority check determines who
can actually take that edge. The graph merges the isolation and ordinary
completion paths and displays the shortest route.

For example, suppose controller 102 claims a revoked object. Controller
202 holds a legitimate recovery credential for the same object and
lifetime. Once the last writer retires, controller 202 still cannot
authorize scrub. Only 102 can present that request with the required
independent evidence. If 102 fails, the model retains custody. A safe
transfer to a replacement controller remains an open design question.

| Attempt | Reason it cannot succeed |
| --- | --- |
| An ordinary requester presents a recovery credential belonging to 102 | The channel principal differs from the credential holder. |
| A CPU witness supplies a correct DMA ticket | The credential's endpoint differs from the message port. |
| A cleanup controller supplies its own final evidence | Only the final-effect role may retire a pin. |
| A read-only domain requests a new store pin | Admission also requires the store right. |
| A stale user requests work after recreation | The old lifetime no longer matches. Even a fresh identity starts with both rights clear. |

Recreation deliberately starts ungranted. The FM15.02 open phase permits
a separate allocator to establish a new lifetime. The FM15.03 refinement
also requires an appropriate user grant before issuing work. A legitimate
grant service is outside the teardown interface.

### What does the confidentiality check observe?

TZ08 compares two executions with the same public inputs and different
private bytes. Every accepted step on the first must also admit the same
public successor and reply on the second. The byte may differ internally
until scrub confirmation clears it. Interchanging the executions covers
the other direction. A denied command is modeled as unchanged state with
a fixed refusal. This checks both payload disclosure and acceptance that
depends on payload contents.

| Proof | Guarantee |
| --- | --- |
| TZ01–02 | Initial grants are arbitrary. Accepted steps preserve the lifecycle, identity, owner and data invariants. |
| TZ03 | Authenticated principal, credential scope, message and retained identity agree. |
| TZ04 | Each action requires its designated role. Recovery is confined to claim and scrub authorization. |
| TZ05 | The claimant persists through quarantine and scrub. Only that claimant can request scrub. |
| TZ06 | User rights never increase. Revocation clears both rights and recreation restores neither. |
| TZ07 | Physical extent and placement epoch remain fixed. Only confirmed scrub can change the byte. The reply contains only status. |
| TZ08 | The accepted commands, public successors and replies are independent of the private byte. |

### Verification and limits

Run `python3 -B scripts/check-teardown-authority.py`. The
[checker](../scripts/check-teardown-authority.py) covers all 11 actions,
127 accepted successor probes and 848 rejection probes. Rejections
quantify over every successor and reply. Each of 17 mutations must
disprove its designated theorem, including a payload-dependent guard,
a reply containing data, a different claimant and a confused issuer
in the imported lifecycle dispatch.

The model assumes trustworthy channel identities, credential lookup and
evidence. One invocation uses one role. This does not establish separation
between people or services that hold multiple credentials. The model
covers one ordinary protection domain, one fixed placement, no-effect
port finals and one private byte. Timing, logs, bus traffic, actual DMA
writes and hardware authentication are outside the observation model.
FM15.04 must decompose the evidence for physical isolation and safe reuse.

## FM15.04 · Physical isolation and safe reclamation

**Candidate result.** A silent DMA request can retire on independent
isolation evidence. That still leaves two translation invalidations,
last-reference authorization and a confirmed scrub before the allocator
can reuse the extent. Missing evidence retains custody at the relevant
stage. A deadline alone cannot discharge any of these obligations.

[![Kleis reclamation net with separate CPU and DMA invalidation branches](../docs/images/fm1504.png)](../docs/images/fm1504.png)

### Evidence required by the Fabric

The [reclamation theory](../theories/teardown_reclamation.kleis)
refines FM15.03 with these conditions. Each row also requires the
original scoped authority and trusted evidence for the opcode.

| Event | Additional conditions |
| --- | --- |
| CPU or DMA final, 6 or 7 | The operation's queue, posted writes and downstream effects have settled, and prior effects are visible. |
| Forced DMA isolation, 8 | The entire relevant isolation domain is covered, submissions are blocked, and all four final conditions hold. The original positive DMA ticket must match. |
| CPU or DMA invalidation, 12 or 13 | Both slots are idle after closure. A scoped endpoint witness certifies completed invalidation once, using ticket zero. |
| Authorize scrub, 9 | The claimant has both receipts and independent confirmation that no reference remains. |
| Confirm scrub, 10 | The scrubber confirms zero payload, cleared initialization and tag metadata, and visibility of the cleared image. |
| Recreate, 11 | The previous lifetime is reclaimed. The new generation starts clean with both receipts and ordinary grants cleared. |

The isolation test reuses [FM11's predicate](../theories/migration_recovery.kleis).
Its correlation number here is the original DMA ticket. FM15.02
independently checks the object, generation, epoch, extent and port.
There is no migration attempt in this path. A placement epoch of zero
is legal and cannot serve as the required positive ticket.

### Replay the join

Load the [editor net](../theories/graph-editor/teardown_reclamation.kleis).
It starts with a quarantined DMA pin and an idle CPU. Follow
`isolate_dma → fanout → invalidate_cpu`. At S3 the CPU has acknowledged
and the DMA translation remains outstanding. The other order is legal too.

| S3 · Only DMA invalidation can advance | S5 · Both receipts allow authorization |
| --- | --- |
| ![DMA invalidation remains pending](../docs/images/fm1504-wait.png) | ![CPU and DMA clear before scrub authorization](../docs/images/fm1504-ready.png) |

The late final and isolation paths merge at S1. The explorer shows the
shortest path through `late_final` even after selecting isolation.
`fanout` makes the two pending obligations visible without changing
the underlying quiet state. The final `observe` edge is editor-only.

The editor completed nine markings and ten edges at limit 256 with one
observed terminal, no cycles and no deadlocks when all responses are
available. The checker separately withholds both DMA retirement routes,
each individual invalidation, scrub authorization and scrub confirmation.
All five cases stop before release.

### Inductive argument and regression checks

RC01 starts with empty receipt history. RC02 composes the receipt and
metadata invariant with the earlier lifecycle, identity and authority
invariants. RC03–04 require complete evidence for every released pin.
RC05 checks the receipt issuer, freshness, endpoint and retained scope.
RC06 guards entry to scrub. RC07 guards release and RC08 consumes the
clean image on recreation. RC09 checks that a receipt leaves the earlier
model's authority, placement, pin and payload fields unchanged.

These steps compose because the gate stays closed from revocation to
reclamation. A confirmed invalidation cannot become stale through a new
admission in that interval. This relies on no other path installing
mappings or creating new references during teardown.

Run `python3 -B scripts/check-teardown-reclamation.py`. The
[checker](../scripts/check-teardown-reclamation.py) compares all 13
actions at 20 control states. Its 542 probes include 40 enabled edges,
rejected actions with arbitrary successors, and all 64 combinations of
isolation signals for both a matching and a stale ticket. It mutates
27 rules individually and requires the designated Kleis theorem to fail
with a Z3 counterexample.

**Limits.** Hardware must produce truthful evidence. This model observes
one byte and a protected cell at fixed placement, with no-effect finals,
one endpoint per port and no simultaneous migration. The last-reference
decision is an input. FM15.05 needs to model shared ownership, churn
and resource limits. Neither controller replacement nor progress under
permanent device silence follows from these safety checks.

## FM15.05 · Shared ownership and teardown quotas

**A global bound alone can leave an unrelated domain unable to start.**
Give two slots to a common pool. A opens an object and drops its last
reference. Its device never provides final evidence. A repeats this with
the second slot. Both slots are safely retained and B cannot open one.
The checker replays the same five requests from empty with one reserved
slot per domain. A's second open fails, its following drop has no effect,
and B gets its slot. This trades idle capacity for isolation.

[![Kleis graph of both reference departure orders and independent B service](../docs/images/fm1505.png)](../docs/images/fm1505.png)

| A waits indefinitely, B can open | B finishes while A remains charged |
| --- | --- |
| ![S5 permits admission for B](../docs/images/fm1505-held.png) | ![S20 retains A after B finishes](../docs/images/fm1505-done.png) |

The [editor net](../theories/graph-editor/teardown_quota.kleis) starts by
opening A's shared object with B's reservation available. Its 22 markings
and 38 edges cover either holder leaving first and all interleavings with
one B cycle. At S20 the experiment ends via an observer. The editor's
single terminal and zero deadlocks describe this experiment only.
A still needs evidence.

### Candidate accounting contract

* Reserve one fixed-size extent, one cleanup record and two pin records
  (CPU and DMA) atomically before admission. With quota Q this bounds
  retained extents and cleanup records by Q each and pins by 2Q.
  Size the sum of reservations against real capacity. A variable-size
  allocator would also need byte accounting.
* Charge the original sponsor through disconnect, quarantine and scrub.
  A protected sponsor identity must outlive the process. A fresh session
  must not reset the account or create unlimited new domains.
* Admit either a private holder or a sponsor and borrower together.
  Each authenticated drop removes just that reference. The last drop
  closes admissions. A repeated drop cannot consume the other reference.
  Coalesce requests in place before queueing. No retry allocates a record.
* Only the closed state supplies FM15.04's last-reference condition.
  Keep the charge until trusted scrub confirmation. A missing receipt
  leaves the slot occupied. Apply backpressure at admission so that
  finishing an existing object never requires another slot.

### Evidence and limits

Run from the repository root with the sibling Kleis checkout available.

```sh
kleis check theories/teardown_quota.kleis
python3 -B scripts/check-teardown-quota.py
python3 -B scripts/check-teardown-reclamation.py
```

The [Kleis theory](../theories/teardown_quota.kleis) checks eight laws,
including quota preservation for symbolic counts, release ordering,
holder preservation and immediate replay. The [checker](../scripts/check-teardown-quota.py)
uses holder sets and recomputes occupancy from four candidate slots.
It explores 2,304 profile-state pairs across all nine quota pairs from
zero through two. Each state exercises six actions on every slot with
valid and invalid authorization, for 110,592 attempts. It compares
240 distinct local cases and the two pool traces against Kleis, checks
all six slot states against a fully invalidated FM15.04 scrub fixture,
and requires Z3 counterexamples for eight individual rule mutations.

Reuse folds fresh lifetimes together. The model assumes FM15.02 identity
checks and FM15.03 authorization, including authentication of each holder.
It abstracts drain and invalidation into the trusted decision to start
scrub. The fixture checks the handoff at that decision. Dynamic re-sharing,
independent borrower revocation, account creation, input flood handling
and physical controller implementation remain outside this model.

From every explored state with positive B quota, B can finish existing
work and admit a fresh object with A frozen, given B's drops, evidence
and service. An unfair scheduler could still run A's retries forever.
FM15.06 must examine wait cycles, starvation and reserved execution
capacity, including shared controller and evidence paths.

## FM15.06 · Recovery service and starvation

**A domain can starve even when every teardown that gets service finishes.**
Start with A and B revoked, each holding a CPU and DMA pin. Give B the
worker seven times in a row. B claims, consumes both finals, invalidates
both translations, authorizes scrub and confirms it. Immediately replace
B with a newly revoked job. The same choices are available again. A has
kept its FM15.05 reservation throughout.

[![Kleis starvation witness with an exit to A and a repeating B cycle](../docs/images/fm1506.png)](../docs/images/fm1506.png)

![The final scrub confirmation returns the explorer to S0](../docs/images/fm1506-loop.png)

The [editor net](../theories/graph-editor/teardown_service.kleis)
projects the shortest B loop from the initial state. One transition
combines dispatch and finish. The exit records service for A. Alternative
orders and other exits are omitted. The eight markings have no deadlock,
yet the ring can repeat forever.

### Candidate service contract

Keep controller identity and parked state in protected records. Return
the worker stack after every action. Reserve a runnable stack outside
the frozen objects and enough independent return capacity for one
evidence handler to run at saturation. A single serialized handler
assumes stable pending evidence upstream and no nested blocking calls.

At every idle boundary choose the preferred **ready** domain, skipping
it if necessary. Pass preference to the other domain after each grant.
A continuously ready job can lose at most one more grant. This assumes
the dispatcher runs, selected actions finish and evidence stays available
until consumed. A turn bit cannot recover a failed controller.

| Control | Shortest failing schedule or wait | Consequence |
| --- | --- | --- |
| Stack in frozen A | Neither controller can begin | Releasing A requires the worker whose stack depends on A |
| Worker parks with pins | A claims before its finals | The handler needs the parked stack to drain A. Early finals can avoid this cycle |
| Two return credits occupied by the jobs | Both claim and time out | Both need evidence to release a credit, both returns need a credit |
| A's claimant lost before authorization | A reaches both invalidation receipts, B releases | A retains custody. A different principal cannot assume authority under FM15.03 |

The [recorded evidence](teardown-service.json) includes shortest BFS
prefixes, wait dependencies and repeating schedules. Job tuples hold
phase, CPU pin, DMA pin, CPU invalidation and DMA invalidation. Each
grant is followed by a separate finish. A dispatch is disabled while the
worker is busy. Weak fairness for continuously enabled grants therefore
permits the unrestricted cycle.

### Verification

The [checker](../scripts/check-teardown-service.py) uses the FM15.04
control transitions from the post-revocation pending state. Each domain
has one job. In the responsive search every eligible receipt can be
processed immediately. Timeout competes with ordinary finals. Each finish
strictly reduces the remaining local path height until release.

* All 32 initial pin and turn profiles released both objects across
  4,104 profile-state pairs, with at most 16 dispatches per pair of jobs.
  This counts work and gives no wall-clock deadline.
* Seven silence controls withhold A's CPU final, DMA final, isolation,
  both DMA alternatives, either invalidation or scrub confirmation.
  Either DMA route alone suffices. The five essential losses leave A
  waiting only on missing inputs. B releases in every case.
* Repeated admission with both pins initially set reached 1,260 states
  per policy. Removing one victim's grants leaves a cycle for each victim
  under unrestricted service and none under rotation. Every such cycle
  must cross the peer's confirmation because local height otherwise
  decreases. The search checks every reachable restart boundary.
* The [Kleis rules](../theories/teardown_service.kleis) passed six laws,
  89 comparisons and six deliberate mutations. The checker compares
  the editor ring with the unrestricted search and checks the recorded
  evidence for drift.

```sh
kleis check theories/teardown_service.kleis
python3 -B scripts/check-teardown-service.py
python3 -B scripts/check-teardown-quota.py
```

Use `--record` on the service checker only to regenerate reviewed evidence.
This search abstracts authenticated receipts and fresh identities. It
does not establish controller replacement, arbitrary queue sizes, or
hardware progress. FM15.07 still needs concurrent migration, reset,
destruction and reuse around the publication boundary.

## FM15.07 · Migration and teardown handoff

**Publication decides which extent survives the move.** Final destruction
blocks new submissions immediately. If a move is active, its controller
keeps sole cleanup responsibility until the migration result is consumed.
Teardown then takes custody of the surviving extent and starts with both
translation receipts clear. A reset alone never chooses the outcome.

[![Two publication orders through controller reset and final destruction](../docs/images/fm1507.png)](../docs/images/fm1507.png)

| Destruction latched before publication | Publication wins before destruction |
| --- | --- |
| ![Abort leaves the source for teardown](../docs/images/fm1507-abort.png) | ![Commit leaves the destination for teardown](../docs/images/fm1507-commit.png) |
| Reject publication, scrub the private destination and record abort. Teardown retires the source. | Finish both invalidations, scrub the old source and record commit. Teardown retires the destination. |

The [editor net](../theories/graph-editor/teardown_handoff.kleis) compresses
two [replayable schedules](teardown-handoff.json) beginning with a complete
copy. Both interrupt the controller, latch destruction while suspended
and resume after fencing. The lower path publishes before interruption.
The editor's seven markings cover these examples only.

### Proposed recovery boundary

1. Keep the publication decision, grant, outstanding tickets, copy
   progress, controller identity, pending result and scrub confirmations
   in a protected record that survives controller reset. The model assumes
   each transition updates this record atomically with its effect.
2. Permit an independent supervisor to latch authorized final destruction
   during suspension. No work resumes until the old execution is fenced
   and the same claimant can restart with a fresh controller incarnation.
   If that cannot happen, retain custody. The incarnation distinguishes
   stale controller commands. Original device completions still settle
   their original operation identities under FM15.02.
3. Finish any accepted move through its ordinary or recovery path.
   Consume its result once, including after revocation. Use a protected
   result sink that survives the requester. A missing requester must
   never be required to run to drain the record.
4. Transfer any remaining pins to teardown, including replied writes
   awaiting physical settlement. A late final after a reply settles
   the pin without issuing another answer. With no earlier reply,
   settlement records one terminal disposition. Recreate only after
   both invalidations and confirmed scrub of the surviving extent.

### Verification and limits

The [checker](../scripts/check-teardown-handoff.py) composes the FM15
migration net with the FM15.04 control transitions. It bounds the search
to one object, at most one move and one controller reset, one outstanding
operation per port, up to one issue per port before notification and two
total per port, one final destruction and one recreation. Exploration
stops at recreation. Generation checks across later work are tested
separately in FM15.02.

* BFS reached **7,425 states and 14,831 edges**. All 162 terminal states
  reached recreation with balanced issue, outcome and settlement counts.
  Topological elimination found no cycles. Reset was reachable in all
  13 migration phases and five retirement phases before recreation.
* Seven damaged checkpoints were rejected, including loss of the
  publication decision, early notification, dropped debt, double answer,
  repeated scrub, wrong outcome and lost result.
* The [Kleis handoff rules](../theories/teardown_handoff.kleis) passed
  seven laws, 88 guard probes and 12 mutation checks. These separately
  check ownership, publication, fencing, stale command rejection and
  result consumption. The graph search abstracts the successful resume
  guard and uses already authenticated events.

```sh
kleis check theories/teardown_handoff.kleis
python3 -B scripts/check-teardown-handoff.py
python3 -B scripts/check-teardown-service.py
python3 -B scripts/check-teardown-identity.py
python3 -B scripts/check-teardown-reclamation.py
```

The handoff checker compares traces and counts against the recorded JSON.
Use `--record` only to refresh reviewed evidence. This conditional progress
result assumes available responders, a scheduled controller and eventual
fenced resume. It excludes repeated resets, permanent controller loss,
torn publication updates, multi-object contention and power failure.
One outcome here means one protected disposition. Delivery across a
crash still requires an idempotent receiver or an equivalent protocol.

Before FM16, map each protected field, transition and evidence source to
MCPUR2. In particular, identify what survives reset, how the old controller
is fenced and how a pending result survives interrupted delivery. The
bounded search cannot establish those hardware properties.

# FM13 · Two movers and end-to-end migration progress

**Result.** The proposed order, protected completion slot and independent
recovery path have no internal deadlock in the composed finite model.
Rotating priority also removes the starvation cycles found under repeated
requests. These results depend on the service guarantees below. The
current hardware contract cannot guarantee that a silent device eventually
releases its memory. Keep live relocation disabled until the implementation
can meet the assumptions.

## The circular wait

[![Kleis editor with two object lanes, destination and engine in the middle, and the inverted acquisition path below](../docs/images/fm13.png)](../docs/images/fm13.png)

In the [contention net](../theories/graph-editor/migration_contention.kleis),
A and B name independent movers. Each moves its own object. A destination
token represents one available extent of the required size. After success
the old source replaces that pool token. The engine token represents the
only copy engine.

| S10 · Mixed order | S3 · Common order |
| --- | --- |
| [![A owns the destination while B owns the engine](../docs/images/fm13-blocked.png)](../docs/images/fm13-blocked.png) | [![A can acquire the engine while B waits](../docs/images/fm13-ordered.png)](../docs/images/fm13-ordered.png) |
| `mixed → reserve_A → take_engine_B` | `ordered → reserve_A` |

In S10 the wait chain is **A → engine → B → destination → A**. Both
acquisition orders reach the same deadlock. Under common ordering, nobody
holding the engine can be waiting for a destination.

| S11 · Pool credit returned | S19 · Both outcomes before observation |
| --- | --- |
| [![B may reserve after A finishes](../docs/images/fm13-handoff.png)](../docs/images/fm13-handoff.png) | [![Both movers finished and both resources are available](../docs/images/fm13-done.png)](../docs/images/fm13-done.png) |

The stock Kleis editor at checkout `6a94dff1` completed **21 markings,
24 edges, one deliberate deadlock and one completed sink**. All markings
and labeled edges matched the independent reference. To reproduce, copy
the net under `examples/petri-nets/graph-editor/` in the serving directory.
Load `migration_contention` in the Petri editor. Enable **Show component
IDs**, choose **Fit**, then **Simulate → Explore from start**. Return to
S0 between branches. From S3 follow `copy_A → finish_A → reserve_B →
copy_B → finish_B`. The combined summary always includes the faulty branch.

## Composing the full control path

The [checker](../scripts/check-migration-contention.py) first compares the
FM11, FM12 and FM13 nets with their reference relations. The small editor
view collapses each move. A separate search expands both movers as follows.

1. Reserve a pool slot and close the gate atomically. Sample all nine
   reachable combinations of CPU and DMA credit, pin and replied state
   from [FM11](migration-admission.md). Open traffic and no-space refusal
   are checked there. A pending request holds no resource.
2. Drain both ports. Honor confirmed cancellation, timeout, late fence
   and trusted DMA isolation. One independently serviced return slot
   carries final events across both movers. Enqueue locks that local
   decision until delivery. The other mover can still run.
3. At ready, claim the engine or allow pre-issue timeout and abort.
   After acceptance the engine stays charged until a final fence, even
   after timeout. Abort before issue needs no copy fence.
4. Use [FM12](migration-publish.md) for image validation, live-grant and
   epoch decisions, atomic publication, both invalidations, containment
   and scrub. Each admitted mover has guaranteed cleanup service. A
   completed scrub returns one pool credit. Notify once before reissue.

Run from the repository root with Kleis, Z3 and Python available.

```sh
python3 -B scripts/check-migration-admission.py
python3 -B scripts/check-migration-recovery.py
python3 -B scripts/check-migration-publish.py
python3 -B scripts/check-migration-contention.py
```

### Finite batches

Each row starts with two pending movers and two attempts each. The reset
profile removes ordinary DMA retirement for A during drain and permits a
trusted isolation fence after quarantine. This models the evidence a
reset must deliver. It assumes the independent path works.

| Destination slots | Profile | States | Edges | Unfinished dead ends |
| ---: | --- | ---: | ---: | ---: |
| 1 | Normal | 2,093 | 4,780 | 0 |
| 1 | DMA isolation | 1,925 | 4,264 | 0 |
| 2 | Normal | 16,961 | 53,252 | 0 |
| 2 | DMA isolation | 15,209 | 45,560 | 0 |

Every row has a single finished state with both notifications complete
for the last round. The search checks dead ends before any observation
step. The [Kleis checks](../theories/migration_contention.kleis) cover
resource order, reserved capacity and message identity. All 64 combinations
of two object IDs, two attempt numbers and two recipients on each side
were checked. The local checker rejects stale attempts, wrong objects and
wrong events at each of 40 delivery cases. Rejected messages have no
state effect. This assumes the ingress can discard them before consuming
the protected slot and fresh identities remain available.

### Why the finite control model progresses

For a finite set of movers with at least one pool slot, consider any
unfinished state reachable under these rules.

* If the return slot is occupied, its consumer can deliver without
  acquiring another contested resource. The issuer cannot change the
  queued decision. This argument requires an independently runnable
  consumer with its own stack and access to the protected record.
* If the slot is empty, any admitted mover can advance or await an
  identified external event. The only additional contested resource
  after admission is the engine. A mover waiting to issue may abort
  without it. An accepted copy can only wait for its own final evidence.
  Recovery and scrubbing must never wait for a resource held by their
  caller. The checker covers 37 local states and both occupancy bits
  (pool full and engine busy) in feasible contexts.
* If only pending requests remain, nobody holds an extent. At least
  one pending request can reserve. If notification is pending it can
  run independently of the pool.

For termination, let H be the longest remaining path in the local
one-attempt relation, with H(pending) = 15 and H(done) = 0. Give each
future attempt another 16 units. Double the sum over movers and subtract
one when the shared queue is occupied. Enqueue decreases this integer by
one. Delivery drops local height by at least one before returning the
queue credit. Every other step also decreases the integer, including
notification followed by resubmission. The checker tests that inequality
on every finite-search edge. The case argument extends to finite batches
using the same resource rules. It excludes infinite internal execution
but supplies no deadline for external responses.

### Repeated requests and starvation

The repeated search immediately submits a new request after each outcome.
It abstracts validated fresh identities and does not simulate counter
wrap. Weak mover fairness means a continuously enabled mover eventually
takes a step. It does not ensure that a mover wins a resource that is
free only intermittently.

A concrete starvation cycle with one pool credit is for B to reserve,
time out with no pins, finish abort cleanup, notify and immediately reserve
again. A is disabled while B holds the credit. With two pool credits B can
similarly occupy the single return slot whenever A tries to enqueue.

| Slots | Grant policy | States | Starvation components for A / B |
| ---: | --- | ---: | ---: |
| 1 | Unrestricted | 447 | 1 / 1 |
| 1 | Rotating | 606 | 0 / 0 |
| 2 | Unrestricted | 4,164 | 7 / 7 |
| 2 | Rotating | 9,896 | 0 / 0 |

Use separate turn bits for destination reservation and return admission.
Every grant passes that resource's next turn to the other mover. Skip an
absent contender. A waiting contender can be overtaken at most once per
resource while it remains eligible at grant times.

The checker searches strongly connected components after removing each
potential victim's actions. A starving mover must eventually stop taking
steps because its local height is finite. An infinite cycle of the other
mover is compatible with weak fairness only if the victim is disabled
somewhere on the cycle. The checker prints a prefix and a repeating path
for each failing profile. These results cover two always-resubmitting
movers with normal response options. Success here means eventual commit
**or abort**. It gives no guarantee of successful relocation on every retry.

## Removing assumptions

| Perturbation | Result and required response |
| --- | --- |
| Mover takes the last return credit | Internal deadlock after a replied DMA pin and timeout. Keep return capacity independent of cleanup. |
| DMA silent and isolation absent | Quarantine indefinitely. With two pool slots the other mover can finish. With one, refuse or defer additional work. |
| Isolation needs the frozen object's stack | Recovery waits for the gate that recovery must reopen. Reserve a separate runnable recovery context. |
| Lost DMA invalidation after publication | Retain old storage and the new binding. Never roll back to stale storage. |
| Copy engine never fences | A keeps the engine and both extents. With two pool slots B can still block at ready if forced to wait for the engine. |
| Same failure with pre-issue abort | B can always complete cleanup in the two-slot test. A remains quarantined. |

The failure profiles exhaust one attempt per mover. A blocked state
caused by a permanently absent external event is an availability failure.
The reference model cannot certify that physical hardware truly supplies
independent recovery, a nonblocking queue consumer or atomic binding changes.
It also abstracts address ranges, data correctness, repeated hardware
resets, queue backpressure before acceptance and torn writes. FM14–FM16
must connect these assumptions to invariants, refinement and implementation
evidence before a system-wide claim is justified.

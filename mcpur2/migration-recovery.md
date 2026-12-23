# FM11 follow-up · Completion credits and device isolation

**The mover can deadlock even after DMA has finished.** If it holds the
last completion slot until drain finishes, the retirement handler cannot
deliver the very event the mover needs. Timeout changes the intended
outcome to abort while leaving that dependency intact.

**Proposed MCPUR-2 rule.** Before closing admission, reserve cleanup
capacity separately and guarantee a return path for every accepted
request. Reject the move with `no credit` if that guarantee cannot be
maintained. Use the maximum possible pin count until closure, or check
the actual count atomically with closure. A stale count reintroduces
the [FM10 race](object-migration.md).

## Reproduce the circular wait

[![Kleis editor showing shared and protected closure, DMA evidence, retirement and quarantine](../docs/images/fm11r.png)](../docs/images/fm11r.png)

The [net](../theories/graph-editor/migration_recovery.kleis) starts with
one old DMA operation assumed outstanding. The first choice selects a
design for the experiment. In both designs `held` represents custody of
the extents and a cleanup credit. Only `safe_close` leaves a distinct
`return_slot`. The `proof` token means final evidence has reached the
producer. Recording it at the mover still costs a slot. The net collapses
enqueue and consumption into `retire` for this single request.

| S9 · Mover owns the only slot | S7 · Retirement has a protected slot |
| --- | --- |
| [![Deadlock with proof, quarantine and held marked](../docs/images/fm11r-blocked.png)](../docs/images/fm11r-blocked.png) | [![The same evidence with a return slot enables retirement](../docs/images/fm11r-safe.png)](../docs/images/fm11r-safe.png) |
| `shared_close → final_dma → timeout` | `safe_close → final_dma → timeout → retire → abort` |

The Kleis Graph Editor completed **14 states and 19 edges**, with no
cycles. One terminal is the deliberate deadlock at S9. The other is the
observation sink after capture or abort. All 14 markings and 19 labeled
edges matched the independent checker. The shared design also gets stuck
if proof arrives through isolation. A better fence cannot fix queue starvation.

To replay with Kleis `6a94dff1`, copy the net into the serving directory
under `examples/petri-nets/graph-editor/`. Load `migration_recovery` in
the Petri editor, enable **Show component IDs**, choose **Fit**, then
**Simulate → Explore from start**. Select S0 between traces. The summary
covers both designs even when viewing the safe path.

## Is one protected slot sufficient?

The [queue checker](../scripts/check-migration-recovery.py) separates
evidence arrival, enqueue and consumption. It explores all interleavings
for 0–4 pins, 0–4 spare slots and two release policies, giving 50 profiles.
Spare slots exclude all capacity held by the mover and other users.

| Return policy | Minimum spare slots for P outstanding pins |
| --- | --- |
| Independent consumer returns each slot immediately | One if P is positive, otherwise zero |
| Completion records keep slots until handoff | P |

A second counterexample uses CPU and DMA with one spare slot. After
timeout the CPU finishes, enqueues and retires. Its record retains the
slot. DMA finishes but cannot enqueue. Abort waits for DMA, and freeing
the CPU record waits for abort. With immediate recycling both requests
retire in either order. A one-slot design therefore requires independent
service, storage for pending evidence at the issuers and a way to remember
retirement after recycling. For a first implementation, budget one slot
per possible pin unless those conditions are established.

After closure, each modeled step advances a requester or fires the single
timeout. No new requests enter. This excludes infinite overtaking within
the finite batch. It leaves arbitration across repeated moves and unrelated
traffic for FM13.

## A silent device is a different failure

[![S4 retains the pin while waiting for final DMA evidence or isolation](../docs/images/fm11r-wait.png)](../docs/images/fm11r-wait.png)

At S4 (`safe_close → timeout`) the return slot is free. Neither hardware
event is guaranteed by the editor. The checker varies those events with
one CPU request, one DMA request and one independently recycled slot.

| Available evidence | Reachable outcomes |
| --- | --- |
| Normal final DMA event only | Ready before timeout or safe abort after timeout |
| DMA silent, independent isolation available | Safe abort after timeout |
| Both absent | CPU retires, DMA stays pinned, both extents remain quarantined indefinitely |

A trusted isolation acknowledgement must match the current positive
attempt epoch, block further submissions, settle queued and posted writes,
cover outstanding downstream operations and establish visibility of prior
effects. A reset request or a local controller acknowledgement alone is
insufficient. The [Kleis predicates](../theories/migration_recovery.kleis)
test all 32 evidence combinations against matching and stale epochs.
Only the complete matching case passes. This assumes a trusted path with
the correct device scope and fresh identity. The graph consumes the pin
once, so a second response cannot retire it again in this attempt.

## Run and interpret

```sh
python3 -B scripts/check-migration-admission.py
python3 -B scripts/check-migration-recovery.py
```

The second command checks the net, four Kleis obligations, the 50 queue
profiles, three device scenarios and 64 isolation cases. Hardware still
has to implement independent delivery and establish the evidence. The
model assumes each accepted event is accurate and does not simulate
reset circuitry, stale transactions across reuse, or loss of controller
state. Keep live migration disabled pending composition. FM12 should
carry the cleanup reservation through copy and publication. FM13 must
check that shared queues and recovery paths preserve the guarantee under
contention, including progress for unrelated objects during quarantine.

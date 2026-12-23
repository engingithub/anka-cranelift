# FM11 · Closing admission and draining old writes

**First bounded result.** With one CPU slot, one DMA slot and one candidate
destination, the mover never captures a baseline or hands off to abort
cleanup while either requester can still write. A device that never fences
can keep both extents occupied indefinitely. This leaves an explicit
recovery requirement for MCPUR-2.

[![Kleis Graph Editor showing CPU above the mover and DMA below it](../docs/images/fm11.png)](../docs/images/fm11.png)

Open the [Petri net](../theories/graph-editor/migration_admission.kleis)
to follow the two requester loops. Each admission takes and returns the
same gate token. The two arrows at the gate represent separate directed
arcs. The mover takes that token permanently for this attempt.

## What wins the race?

After `initialize`, the source has one owner, the destination is free,
the gate is open and both ports have a credit. Each credit represents
one idle slot. The following traces omit initialization.

| Schedule | Result before observation |
| --- | --- |
| `compete → refuse` | Another allocator won. The mover has no reservation. Normal traffic remains legal. |
| `close → capture` | Reservation and closure occur in one firing. Neither port can enter afterward. |
| `admit_cpu → admit_dma → close` | Both pins survive closure. Reversing admission order produces the same marking. |
| `admit_dma → close → cancel_dma → capture` | Confirmed physical cancellation restores the credit. A cancellation request alone has no effect. |
| `admit_dma → close → timeout → reply_dma` | The owner and reservation remain in quarantine. Only `fence_dma` can fire. |
| Continue with `fence_dma → abort` | Both slots are idle. Cleanup inherits the source and destination. No copy can begin. |

[FM10](object-migration.md) demonstrated a missed write when a separate
census preceded closure. Here a submit that wins the race consumes a
credit required by capture. If closure wins, the submit lacks the gate.
There is no snapshot of the pin count that can become stale.

## Read the Graph Editor traces

| S26 · Both pins held | S14 · One DMA pin | S9 · Timeout with both slots idle |
| --- | --- | --- |
| [![CPU and DMA admitted before closure](../docs/images/fm11-pins.png)](../docs/images/fm11-pins.png) | [![DMA can reply, confirm cancellation or time out during drain](../docs/images/fm11-wait.png)](../docs/images/fm11-wait.png) | [![Idle ports permit abort in quarantine](../docs/images/fm11-abort.png)](../docs/images/fm11-abort.png) |

These are separate paths. S9 illustrates why timeout can lead directly to
abort **only when both credits are already available**. S26 was discovered
but had yet to be expanded when the editor stopped.

To reproduce, copy the net into the Kleis server's
`examples/petri-nets/graph-editor/` directory. In the Petri editor load
`migration_admission`, enable **Show component IDs**, choose **Fit**, then
**Simulate → Explore from start** with the default 256-state limit.
Select a reachable state by its path. The explorer has its own cursor.

Kleis `6a94dff1` reached its 60-second budget after 34 states and 63 edges.
All returned markings and labeled edges matched the independent model in
this run. The exhaustive counts below come from the repository checker.

## Reproduce the bounded checks

Run from the repository root with Kleis and Z3 available.

```sh
python3 -B scripts/check-migration-admission.py
```

The [checker](../scripts/check-migration-admission.py) enumerates the
expected markings independently of the file, then traverses the actual
unit arcs. It compares every enabled action and successor and rejects
duplicate tokens. It also reruns the FM10 split and atomic searches.

* **49 markings and 150 labeled edges.** Five mover phases times three
  CPU conditions times three DMA conditions give 45 markings. Start,
  ready, aborted and observed account for the other four. The only
  terminal is the shared observation sink. No other marking is stuck
  when all modeled events are available.
* **Four Kleis obligations and 183 concrete checks.** The
  [guards](../theories/migration_admission.kleis) cover 135 phase and
  handoff cases and 48 retirement cases. They reject duplicate retirement
  on an idle slot, wrong ports, stale tickets and incomplete fences.
  The net assumes validated events. It abstracts ticket allocation and reuse.
* **Three faulty nets rejected.** Remove the gate input to CPU admission,
  DMA credit at capture or CPU credit at abort. Each change violates
  the expected choices, token safety or successor marking.

## What progress requires

While open, repeated requests can cycle forever. Even after refusal the
observer waits for idle slots. The three observer transitions merge
outcomes for display only. They implement no hardware release.

For the 18 draining and quarantined markings, assign each pin 2, each
replied slot 1 and each idle slot 0. Add 2 during drain or 1 in quarantine.
Ready and aborted have rank 0. Every enabled step after closure strictly
decreases this sum until handoff. This excludes an internal cycle while
draining. It gives no wall-clock deadline for the next event.

The model assumes each port can deliver completion independently of the
mover. Withhold the DMA fence in the late-reply trace and there is no
remaining action. Keep the memory quarantined until a trusted fence or
a separately verified isolation mechanism rules out further writes.
A timeout alone supplies no such evidence.

**Follow-up.** The [completion and recovery experiment](migration-recovery.md)
reproduces the last-credit deadlock and checks two return policies and
stalled DMA. [FM12](migration-proof-plan.md) can take the ready handoff
with both extents held. Copy, publication, rollback and eventual release
remain outside this search.

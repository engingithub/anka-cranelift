# Fabric investigation 04 · Verify relocation before implementing placement

**Decision.** Verify the migration contract before committing MCPUR-2 to
a placement representation. The initial fixed-placement proposal was a way
to limit early boot code. It left open how an active transaction would
survive a later change to that representation. The [controller results](device-placement.md)
and [fragmentation experiment](compaction.md) make that an immediate design
question. The current work establishes a bounded control model. The
implementation gate below remains open.

## What fixed placement would mean

For a machine with migration disabled, the allocator may assign an unused
extent when it creates an object. While that identity is live, every
attempt to change its physical base must return a defined refusal without
changing reservations, backing bytes, tags, grants or placement version.
A repeated request for the same binding may be an idempotent success.
Both direct placement and explicit movement must enforce the same rule.
A guest cannot write the placement table directly.

The guest may allocate new objects, retire old ones and coalesce adjacent
free space. Retirement must still fence outstanding effects before reuse.
A fresh identity and a scrubbed extent are required. A fixed machine can
therefore suffer a contiguous-allocation failure even with enough free
bytes. Report that failure to the caller. Never silently move the object,
retire a live identity or retry forever.

A fixed boot fixture exercises only a subset of the eventual machine.
It provides no evidence for live migration. Even a fixed implementation
must account for outstanding requests, retirement and translation lifetime.
Do not make a permanent physical address part of an application capability
or ABI. The reference respects I3 by preserving authority across moves.
Disabling movement is a documented restriction for a fixture.

## What other systems teach us

The [OS comparison and measurements](compaction.md#evidence-from-other-systems)
explain the tradeoffs. The design choices translate into verification
questions for Anka.

| Precedent | Requirement to check here |
| --- | --- |
| [Linux migration entries and locks](https://docs.kernel.org/6.12/mm/page_migration.html) temporarily block access | Close admission atomically with counting outstanding accesses. A contending CPU must wait or retry without acquiring an old binding |
| [Linux DMA pins and invalidation](https://docs.kernel.org/6.12/core-api/pin_user_pages.html) involve the driver in stopping device access | Distinguish a deadline from a fence. An acknowledgement must cover every possible later effect of the old transfer |
| [FreeBSD contiguous reclamation](https://cgit.freebsd.org/src/tree/sys/vm/vm_page.c?id=1fee99800a79887b9037749a34d09f2acab082c0#n9086) needs destination pages and can fail. [Apple XNU](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/vm/vm_resident.c#L6583) budgets for substitute pages and a free reserve | Reserve destination and bookkeeping capacity before blocking access. Cleanup must not require an allocation from the exhausted pool |
| [Linux zsmalloc](https://docs.kernel.org/mm/zsmalloc.html) uses handles to support movement | Keep identity and rights stable. Change the placement version and preserve protected metadata during the copy |
| [Windows contiguous-buffer guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-mmallocatecontiguousmemory) favors early allocation and reuse | Reserve boot-critical buffers ahead of time. Ensure migration can run without moving the stack, metadata or device resources it needs |

## One move of an ordinary RAM object

The guest allocator chooses a candidate and reserves a disjoint destination.
The guest kernel requests migration. Fabric orders the transition with
CPU and device accesses. The following diagram describes the candidate
protocol, including externally confirmed events.

```text
                          reserve and close
open ───────────────────────────► drain ── all retired ──► copy
                                    │                       │
                                timeout                 timeout
                                    ▼                       ▼
                              wait for pins           wait for copy fence
                                    │                       │
                                    └─────► scrub candidate ◄┘
                                                  │
                                              aborted

copy ── complete ──► staged ── publish ──► invalidate ──► scrub old ──► success
  │                     │
  └─ fenced failure ────┴─ failed final checks ──► scrub candidate ──► aborted
```

1. **Reserve and close.** Failure to reserve leaves the source open.
   Successful admission blocks new pins. Outstanding operations keep their
   existing pins until their final effect is fenced.
2. **Drain and copy.** Wait for both CPU and device pins. A copy can start
   only after both clear. Copy bytes and protected metadata into inaccessible
   storage. A failed or partial copy may be discarded only after the copy
   engine has stopped writing.
3. **Publish.** Check current authority, a complete image and a fresh version.
   Atomically switch the authoritative placement and allocator ownership.
   Mark the old extent unavailable for reuse. Retain the lifetime generation.
4. **Finish.** Confirm stale translations have been invalidated, scrub the
   old extent and release it. Only then report success and reopen access.
   Failure after publication must finish forward or contain the object.
   Before publication, abort keeps the original binding and version.
   Reopen only after the destination is safe to release.

## Why timeout alone is insufficient

Suppose NIC RX has prepared a write to the source. Closing the gate
prevents new accesses. The timer expires. If the controller treats the
deadline as a completed transfer, it could release a page before the
original write arrives. The model retains the pin. When the late completion
arrives, this attempt aborts and preserves the original binding. An
analogous rule applies to a late copy completion at the destination.

A permanently silent device may keep the affected object unavailable.
The machine needs a reset or isolation mechanism whose acknowledgement
guarantees that no old write can arrive. Until that guarantee exists,
quarantine is safe for this model but progress is conditional. A stalled
object must not block the mechanism needed to retire its own requests.

## Verification performed

Run these from the repository root with Kleis and Z3 available.

```sh
python3 -B scripts/check-fabric-placement.py
python3 -B scripts/check-fabric-migration.py
```

The [Kleis migration model](../theories/fabric_migration.kleis) imports the
[placement gate](../theories/fabric_placement.kleis). The [checker](../scripts/check-fabric-migration.py)
compares it against an independent event table. The [negative cases](../theories/fabric_migration_false_witnesses.kleis)
must be explicitly disproved. A parser error or solver timeout fails the run.

| Evidence | Observed result |
| --- | --- |
| Existing placement rule | 7 obligations passed, 3 false claims disproved, 6 mutations caught |
| New migration control | 9 obligations passed, 4 false claims disproved, 7 mutations caught |
| Migration disabled | 4 reachable states, 8 state-changing edges. Start never leaves the open phase |
| Migration enabled | 20 reachable states, 36 state-changing edges |
| Cross-check | All 312 combinations of reachable state and 13 action classes matched, including unavailable actions |
| After closure | 5 successful and 31 abort paths across all initial pin combinations, excluding unchanged-state steps |

The count includes one CPU and one DMA slot, each empty or occupied.
The graph ends at success or abort for one attempt. A decreasing rank
bounds the path to at most eight state changes after admission closes.
This is no wall-clock bound. Unavailable actions can repeat forever and
the model assumes progress of retirement, copying, invalidation and
scrubbing. Path counts do not predict operational failure rates.

## Remaining gates in priority order

1. **Data and authority refinement.** Model the reserved extents, disjointness,
   allocator records, bytes, tags, aliases, grant changes during a move,
   finite version exhaustion and the exact publish point. Today readiness,
   freshness and fences are trusted inputs. Model disabled-mode error
   reporting and retirement as well as admission.
2. **Progress and recovery.** Model multiple outstanding operations, late
   completion IDs, arbitration fairness, cancellation, repeated moves and
   device reset. Verify that cleanup can run without the migrating object.
   Cover failure after publication and an unresponsive invalidation target.
3. **Implementation conformance.** Replay the schedules against MCPUR-2
   before enabling migration. Require either a drained transfer or a
   rejection before any stale effect. Exercise both placement entry points
   and verify metadata preservation. Recheck the original controller
   discrepancies against the chosen ordering contract.

The next task is gate 1. The earlier proposal to defer all migration
verification until after boot is superseded. The bounded checks above
do not certify a working migration engine or unconditional deadlock freedom.

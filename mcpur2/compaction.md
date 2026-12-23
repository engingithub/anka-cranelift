# Fabric investigation 03 · Does Anka64 need live relocation?

**Recommendation.** Preserve the option to relocate eligible live RAM
objects. Keep the binding stable while an operation can still touch it.
The first machine can reject moves until it supports coordinated migration.
Permanent immobility would constrain future allocation policy.

The [controller experiments](device-placement.md) ruled out one shortcut.
Changing a table entry while a transfer is prepared can send that transfer
to the old backing. They did not assess the cost of keeping objects fixed.
This investigation addresses that separate question.

## Evidence from other systems

| System | What it does | Implication |
| --- | --- | --- |
| [Linux compaction](https://docs.kernel.org/admin-guide/mm/concepts.html#compaction) and [migration](https://docs.kernel.org/6.12/mm/page_migration.html) | Moves eligible pages to form contiguous ranges for requests such as huge pages and DMA buffers. Migration blocks access during the transition and checks remaining references. It can abandon the attempt. | A live owner can retain its logical address while physical backing changes. The caller needs a failure path. |
| [FreeBSD vm_page_reclaim_contig](https://cgit.freebsd.org/src/tree/sys/vm/vm_page.c?id=1fee99800a79887b9037749a34d09f2acab082c0#n9086) | Tries to evacuate a candidate physical run. Even the relocation operation needs free destination pages. | Reserve space for the move before disturbing the source. |
| [Apple XNU vm_page_find_contiguous](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/vm/vm_resident.c#L6583) | The source explicitly accounts for in-use pages that may require substitutes and protects a free-page reserve during the search. | Defragmentation must leave enough memory to make forward progress. |
| [Linux zsmalloc](https://docs.kernel.org/mm/zsmalloc.html) and [migration code](https://github.com/torvalds/linux/blob/master/mm/zsmalloc.c#L1539) | A specialist allocator uses handles and compacts partially occupied storage by copying objects between pages. | A stable handle and a movable location are compatible. This is closer to object migration than ordinary VM page migration. |
| [Windows driver guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-mmallocatecontiguousmemory) and [Linux DMA mapping](https://docs.kernel.org/6.2/core-api/dma-api-howto.html) | Microsoft recommends allocating scarce contiguous buffers early and reusing them. Linux supports scatter/gather lists. | Avoid creating avoidable demand for contiguous memory. Check the device's segment limits. |

Linux runs compaction in the background or in the allocation path. Its
[tuning documentation](https://docs.kernel.org/admin-guide/sysctl/vm.html#compaction-proactiveness)
warns about latency spikes. The [DMA pinning guide](https://docs.kernel.org/6.12/core-api/pin_user_pages.html)
describes stopping device access and releasing pins under invalidation.
These techniques require explicit driver cooperation.

Mansi and Swift's [Characterizing Physical Memory Fragmentation](https://arxiv.org/abs/2401.03523)
studied 248 machines for a week. File caching and page reclamation contributed
to fragmentation. Their workload observations motivate collecting our own
traces. They cannot predict Anka's allocation failure rate.

## Anka evidence

[PhysicalPlacementManager](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/placement.rs#L172)
rounds to 4 KiB pages and needs a single free extent. Returning adjacent
extents merges them. Live allocations between holes prevent coalescing.
The [bounded placement manager](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/placement/bounded.rs#L124)
also searches for a sufficiently large hole and separately checks claim
capacity. The [hosted stack and trap pools](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L1251)
use exact-size reuse. Measure these pools separately.

Anka's [A2.2 heap test](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/scoped_pointers/heap/placement/tests.rs#L417)
passed at b1c0b09. It explicitly expects a 12 KiB reservation to fail with
16 KiB available in separated 8 KiB holes. It exercises physical and virtual
placement failures separately. The following is a candidate physical layout
change for that geometry, with each cell representing 4 KiB.

```text
Before    . . B B . . D D     largest hole  8 KiB
After     B B . . . . D D     largest hole 16 KiB
```

Moving B can help only if its two pages are movable, a destination is
reserved, and all affected state moves correctly. The original test uses
private reservations. The public Fabric move API cannot migrate private heap
objects. Physical compaction also cannot cure a fragmented virtual range.

### Bounded experiment

The [new test](../tests/placement_fragmentation.rs) runs the reference
placement manager in an eight-page pool. Fill it with eight independent
one-page objects, then free four in every possible combination. Try one
new allocation per fresh fixture. On failure, verify the allocator and
mapping are unchanged. For the hypothetical recovery, count occupied pages
in every candidate window without pins and independently enumerate legal
final layouts. Both calculations agreed.

| Request | Layouts | Fits now | Needs 1 move | Needs 2 moves | Impossible |
| --- | ---: | ---: | ---: | ---: | ---: |
| 12 KiB, no pins | 70 | 25 | 45 | 0 | 0 |
| 16 KiB, no pins | 70 | 5 | 45 | 20 | 0 |
| 12 KiB, two pins | 420 | 150 | 228 | 27 | 15 |
| 16 KiB, two pins | 420 | 30 | 165 | 75 | 150 |

The pinned cases consider all six choices of two fixed live pages per
layout. Only initial allocation outcomes were executed on Fabric. Pins and
movement costs are mathematical comparisons. Larger indivisible objects,
temporary buffers, metadata capacity and concurrent changes can reduce
recoverability. These counts describe layout possibilities, not probabilities.

From the repository root, run

```sh
cargo test --locked --test placement_fragmentation -- --nocapture
cargo test --locked --manifest-path ../anka/Cargo.toml --lib \
  --target-dir "$PWD/target/fragmentation-reference" \
  a22_fragmented_total_does_not_satisfy_a_contiguous_request
```

## Proposed contract and priorities

1. **Guest allocator** records requested rounded size, total free bytes,
   largest eligible extent, claim availability and pinned bytes per pool.
   Count misses due to separated holes independently of actual exhaustion.
   Coalesce free space first. Try early reservations for fixed device needs.
2. **Guest kernel** selects cold movable objects on demand under a bounded
   copy budget. Start with ordinary RAM. Exclude MMIO, ROM, active kernel
   resources and pinned transfers. The allocator must reserve the destination
   while the source is still owned.
3. **Fabric** gates new access and drains existing CPU and device requests
   for that binding. A stalled device needs a timeout and containment rule.
   A timeout alone cannot prove that a late write is impossible. Keep the
   old extent reserved until that uncertainty is resolved.
4. **Trusted migration** transfers bytes and all protected metadata while
   access is blocked. Preserve logical identity, lifetime generation,
   permissions and guest addresses. The [current placement function](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L280)
   clears pointer cells on a changed base and performs no such copy.
   A byte-only copy cannot implement transparent migration.
5. **Publish** the new binding with a fresh placement version and
   coordinated allocator records. Invalidate stale translations before
   resuming access. Scrub and recycle the old extent only once old effects
   cannot arrive. Before publication, a failed copy leaves the original
   authoritative and the destination inaccessible.

If traces show that large indivisible objects dominate failures, compare
whole-object moves against a per-object page map. Scattered physical pages
could preserve a contiguous logical range. The latter adds translation and
metadata costs, and requires full-span validation across page boundaries.

**Priority.** The [coordinated migration contract](migration-verification.md)
and its remaining verification gates take precedence over implementation.
The first bounded model covers a conflicting move, CPU and DMA pins, copy
failure, timeout and late completion. Data fidelity and recovery remain open.

For later performance evaluation, record allocation traces during actual
compiler, editor and device workloads. Compare coalescing, segregated pools
and bounded migration by recovered requests, bytes copied, time blocked
and failed moves.

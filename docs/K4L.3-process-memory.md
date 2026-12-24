# K4L.3 · Native process and memory management

**Decision.** Port the existing general Anka kernel's launch and collection
paths. Preserve [K4L.2](K4L.2-launch.md) as a hardware regression. Its
one slot, immutable template, entry zero and two identity mappings cannot
serve as the system interface. [K4L.1](K4L.1-reference.md) supplies one
compatibility case. The system must also run different applications
concurrently and return to a live shell in the same boot.

## Source and evidence

Audited the files present in `~/git/cee/anka` at
`65c193f338beb024b700e1e506df3974f1f301ca`. The only untracked entry
reported was Archive.zip. Source references below are relative to
`src/anka64/` there. Both commands copy the current inputs into temporary
directories. Run them from anka-cranelift.

```sh
python3 -B scripts/audit-k4l3.py
python3 -B scripts/check-k4l.py
```

The [focused test driver](../scripts/audit-k4l3.py) selected 437 hosted
tests. 436 passed, zero failed and one was ignored. The SA148 protected C
terminal callback requires a separate runner fixture. The remaining 2,213
library tests were filtered out. The reference capture independently
reproduced ten launch cases and all 15 evidence files. This establishes
hosted behavior only. K4L.3 has no native acceptance result yet.

| Area | Selected | Evidence |
| --- | ---: | --- |
| Kernel process tests | 30 | P82 two children, early and late WAIT, stale and foreign handles, P84b descriptor and layout checks, input teardown, receive scheduling and completion across reuse |
| Application admission and bounded runner | 14 | TC123 callable entry, image geometry, application envelope |
| Addressing and placement | 27 | Single-span translation, disjoint extents, failed placement rollback, stale authority after physical reuse |
| Fabric tests outside the heap group | 52 | Derivation, sealing, revocation and physical overrun |
| Heap and protected allocation | 275 | Fabric heap, scoped pointers and kernel heap service |
| Native events and sessions | 39 | Includes the one ignored callback. Incarnation death, reconnect and orphan settlement ran. |

## What the hosted OS does

### The general scheduler and the application runner have different jobs

* `os.rs:116–186,1092–1147,1481–1538` stores a core per process, a PID,
  parent key, wait records, async ledger, result, owned resources and
  capability table. ProcessKey is a slot and generation. Mailboxes and
  lifecycle tables follow the process slot. A PID, a lifecycle handle,
  an object ID and a hardware context ID have different lookup rules.
* `os.rs:2286–2340,2497–2538` drains completions, rechecks waits, reaps
  orphans and advances heap cleanup. A Running process can still be
  blocked on a child, I/O, receive, device event, heap free or native
  event, or be paused. The heap worker is serviced separately. Preserve
  this progress when every ordinary process is blocked. A hosted core
  per process does not require one physical CPU per process.
* `os/application_run.rs:11–63` deliberately restricts the initial
  supervisor and cleanup worker to one child attempt, with no timer or
  registered devices. Keep that policy intact. Use the general scheduler
  for multi-process acceptance. The two-slot projection in
  [K4](../kernel/k4/project.py) is also a bounded test.
* `core.rs:198–279` shows why copying scalar registers is insufficient.
  Preserve the PC, SP, flags, privilege, domain and agent binding, maps,
  trap vector, interrupts, pending events, return authority, saved event
  contexts, pointer pairs, activations, literal/static scopes, string
  cursor and heap ownership. Classify which fields belong to the physical
  CPU and which follow the process. Preserve protected state using checked
  hardware save/restore. Guest memory cannot synthesize tags or return PCs.

### Three separate memory decisions

1. **Virtual layout.** `core.rs:70–100` maps virtual extents to object IDs
   and offsets. `core/addressing.rs:9–29` requires an entire nonempty access
   to resolve through one unambiguous mapping. Reject arithmetic wrap,
   overlap and stitching even for adjacent pieces of one object. Different
   processes may reuse the same virtual addresses. `placement.rs:397–456`
   constructs page-aligned layouts with an explicit limit.
2. **Authority.** `fabric.rs:309–339,787–818,1032–1068` separates object
   generation and state from address translation. Derive only within
   one current parent capability, with a permission subset and the right
   object kind. Preserve protected stack ownership and sealed code rules.
   A map cannot authorize access. Seal and revoke invalidate old grants.
   `fabric.rs:1223–1258` rechecks authorization and the physical span at
   commit. A native implementation must also prevent reuse while a prepared
   operation could still affect the old extent.
3. **Physical placement.** `placement.rs:120–285` already provides
   owner-bound allocation, coalescing and rollback on Fabric refusal.
   `fabric.rs:252–305` enforces placement overlap and heap exclusion.
   `move_object` changes translation and changed placement clears pointer
   cells. That operation alone cannot preserve live data, pointer tags
   and outstanding transactions. Keep live extents pinned until coordinated
   migration is implemented and verified.

### Where the hosted assumptions stop working

**Process memory has a separate allocation path.** The developer runner
preflights space above the placement pool and physical high-water mark
for exactly two stacks and two trap extents (`dev_runner.rs:473–501,708`).
The kernel reuses scrubbed exact-size extents or advances `next_phys`
(`os.rs:1251–1276`). In `prepare_process` at lines 1375–1480, placement,
initialization and sealing results are not all propagated as errors.
The two-process preflight cannot cover arbitrary later launches. This
is a porting constraint identified by inspection. The hosted tests did
not demonstrate a crash.

Use fallible reservations for every launch. Account for physical RAM,
the image pool, dedicated heap pool, device reservations, resident kernel,
process stack, trap storage, protected state and table capacity. Keep
disjoint pools or use one checked ledger. Reconcile each reservation with
Fabric placement. Scrub before exposure, unwind unpublished resources in
reverse order and preserve existing owners on failure. Guest policy chooses
extents. Fabric independently checks physical boundaries and authority.

**Entry selection is global in the current runner.** `Kernel` holds one
optional application entry binding. `os/application_entry.rs:25–65`
rejects a second selection and checks the sealed object, generation,
geometry and chosen entry. Carry those checks into a private launch
record for each pending child. Bind the record to the parent and image.
Revalidate before first dispatch. Test two different images and two
instances of one image. Never overwrite the first launch's selection.
Preserve direct and callable entry behavior.

**The hosted trap vector ends in HALT.** `prepare_process` builds a
separate stack and sealed trap object, plus code, literal and initial
mappings. For a callable entry the launcher starts at trap base plus 16.
The native kernel needs actual TRAP handling and checked ERET. Keep the
CALL that creates return authority and the exit sequence. Distinguish
the executable launcher from privileged trap handling.

### Launch, collection and cleanup

* `os.rs:2876–2910,2979–2985,3493–3549` routes lifecycle SPAWN and WAIT
  through the scalar ABI. Protected applications have a narrower allowlist.
  A nonzero R8 selects extended spawn even with zero descriptor counts.
  Preserve the source's separate 64-grant and 64-map request limits
  (`os.rs:582–583`). These are per-call bounds. Neither sets process
  capacity. Copy descriptor tables once, validate layout and authority,
  derive RX and separate literal READ, then initial grants. Every map
  requires covering authority (`os.rs:3950–4045`).
* `os.rs:1835–1870,4047–4097` resolves WAIT in the caller's own lifecycle
  table. Handle zero is valid. A handle selects a lifecycle slot and
  generation that point to a particular child incarnation. Distinguish
  rejection before publication (SPAWN returns all ones) from a published
  child that fails admission (collectible ProtectionFault without a fetch).
  WAIT can collect immediately or block. Return the authorized R0/R1 pair
  once. Invalid WAIT returns all ones and zero.
* `os.rs:1960–2110` separates death, Zombie retention and reclamation.
  `os/native_events.rs:406–418` can defer reap for outstanding custody
  and descendants. Retire pointer frames, close input and heap ownership,
  destroy owned stack/trap objects and domain, clear per-slot state and
  advance the generation. Retire a slot on generation exhaustion.
  Preserve shared code and other owners' objects. Hardware retirement
  alone cannot collect a child or authorize delivery.
* `os/heap_application.rs:128–344`, `os/heap_work.rs` and
  `os/heap_cleanup.rs` tie allocations and outstanding work to trusted
  owners. Free can block. Preserve the cleanup worker's authority to
  drain, scrub in chunks and release, including after process death.
  Reuse must reject stale completions without disturbing another client.

## Revised implementation sequence

Before K4L.3c, follow the [MCPUR2 reuse audit](MCPUR2-reuse-audit.md).
Use the existing Anka protected context and launcher checks. Verify the
16 KiB single-object stack and user fetch at 0x5010 alongside supervisor
port access at that address.

**We should reuse the existing OS logic throughout this effort.** Compile
the current Anka kernel and services from `~/git/cee/anka`. Keep process
creation, scheduling, WAIT, delegation and cleanup decisions in guest
software. When a host dependency blocks compilation, isolate that dependency
and verify the port against the original code. Record any divergence.
MCPUR2 and QEMU implement the hardware operations the kernel needs.

| Step | Implementation | Required evidence |
| --- | --- | --- |
| [K4L.3a · Hosted reference captured](K4L.3a-hosted.md) | Extend verification/reference/k4l and the hosted capture using P82 and P84b1. Keep the existing corpus frozen. Record parent, two live children, lifecycle keys, object maps, extents, grants, event state and resource counts. Inventory Rust dependencies and unsupported CLIF for the actual launch and WAIT functions. | Two children coexist before either is collected. Vary layout, exit order and scheduling. Record denial, fault, delayed cleanup and reuse. Check the selected policy reaches every layer. |
| [K4L.3b · Scalar machine resources](K4L.3b-resources.md) | Specify guest-visible operations and failure results before coding. Implement profile-sized object, domain, map and context storage in MCPUR2 and standalone QEMU. Bind operations to the executing supervisor and actual generation. Provide private stage, publish, park, restore, abort and retirement. | Run the same machine tests at multiple capacities. Exhaust each resource independently. Deny wrong owners, stale generations, unpublished dispatch, register forgery and reuse with outstanding work. Verify first fetch and each memory access use installed mappings. |
| K4L.3c · Native launch | Port actual Rust kernel logic under kernel/ through rustc_codegen_cranelift and the Anka backend. Implement guest-owned process and lifecycle tables, allocation, admission, scheduling and rollback. Start with the scalar supervisor and explicit layout. Keep nonempty descriptor delegation in K4L.4. | Reproduce K4L.1 control data, selected entry 32 via CALL at 20496, handle zero and exit 42. Check alternate layouts and admission failures. No host child selection or preloaded grants. |
| K4L.3d · Native collection and concurrency | Implement immediate and blocked WAIT, authorized result delivery, ERET, orphan handling and safe reclamation. Integrate protected preemption with dynamic identities. | Match the K4L.3a reference with a parent and two live children. Preempt in nested calls. Collect out of order, reject repeat and foreign WAIT, recycle slots and extents, and preserve a surviving sibling through failure. |

Use machine capacities and guest policy as distinct inputs. Test a small
profile at its limit and a larger profile above that limit. Preserve
`config/application-run.conf` for the bounded runner. Instruction quantum,
round count and dispatch budget are distinct from RAM and process counts.
For the general profile record actual limits, peak use and return to
baseline, including retained caches and deliberately deferred cleanup.

**Exit gate.** Apply the [five acceptance levels](../mcpur2/os-boot-plan.md#native-binary-acceptance)
to each native slice. Record source, AOM and protected metadata, ankald
relocations and hashes. Compare against hosted Anka and run the identical
linked bytes on MCPUR2 and bridge-free QEMU. Compare semantic events across
schedules and account for guest handler instructions separately. The
host may load a boot image, supply devices and record evidence. Guest
software must choose and launch children. The [interactive shell test](Interactive-QEMU.md)
remains a later system gate with installed authority and real services.

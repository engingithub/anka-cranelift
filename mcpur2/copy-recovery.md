# FM16.03 · Interruptible copy and recovery

**A full copy can still require rollback.** A timeout before publication
selects abort, even if every byte arrives later. Once publication changes
the authoritative binding, recovery can only finish forward. The active
side determines which storage to preserve. The caller supplies no address
to the scrubber.

| Copy timeout before publication | Fault after publication |
| --- | --- |
| ![FM12 waiting for the engine fence](../docs/images/fm12-timeout.png) | ![FM12 waiting for DMA invalidation](../docs/images/fm12-delay.png) |

These [FM12 model screenshots](migration-publish.md) illustrate two waits.
The [Rust replay](examples/recovery.rs) and [recorded counts](evidence/recovery.txt)
exercise their implementation in the [standalone Fabric](src/lib.rs).

## What the fixture enforces

1. Close admission and wait for both physical pins. Begin copying only
   after the last posted effect settles. Keep the destination private.
2. Advance a contiguous byte prefix. Copy initialization alongside data.
   Install a pointer tag only after the complete eight-byte cell arrives.
   A short trailing cell has no tag. Reject duplicate, decreasing,
   out-of-bounds and stale progress reports.
3. On timeout retain both extents. Late reports may advance the prefix
   but only the matching final fence ends engine custody. Failed, short
   or timed-out work goes to discard. If the fence never arrives the
   gate remains closed and the attempt stays charged.
4. Compare data, initialization and tags at the final fence and again
   at publication. A fault after verification or a revoked grant at the
   switch selects rollback. Scrub the private side and retain the source,
   its drained writes and its epoch.
5. On publication switch the binding and increment the placement epoch.
   A later fault preserves all receipts obtained so far and requires
   the recovery path. Only distinct CPU and DMA receipts for this attempt
   permit clearing the old source. Destruction cannot release the new
   owner while that cleanup is pending.

The earlier synchronous replay calls the same transfer operations in one
turn. Explicitly started copies require an explicit
engine fence. The fixture trusts the caller for that signal.

## Evidence

The matrix starts in both physical orientations. Each 19-byte image has
two complete cells and a three-byte tail. A posted DMA write changes bytes
12 and 13 and clears the second tag. The oracle checks the source and
private prefix after every byte. Each timeout position from zero through
19 is paired with every possible later prefix through 19.

| Schedules | Count | Expected outcome |
| --- | ---: | --- |
| Timeout with zero or more late bytes | 420 | Abort after final fence |
| Failed final or short success | 78 | Abort |
| Interruption or revocation after verification | 4 | Abort |
| Fault before, between or after receipts, both orders, with and without destruction | 24 | Commit after both receipts |

All 526 schedules passed. Additional unit tests corrupt each image field
before and after verification, inject stale reports from an aborted
attempt and destroy a partially copied object. The full suite passed
17 Rust tests and detected 20 deliberate mutations. The 46 serialized
schedules and 940 closure schedules still match their archives.

Run from the repository root.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --example recovery
python3 -B mcpur2/check-replay.py
```

## Remaining boundary

This experiment injects events between calls on a single worker. The
Fabric object survives intact. Copy progress, fencing and invalidations
come from the trusted harness. Scrub is synchronous and tags are Boolean.
A returned outcome does not establish durable delivery across a crash.

For FM16.04, exercise the [FM15.07 handoff](teardown.md#fm1507--migration-and-teardown-handoff)
across a controller restart. Define the retained record, fence the old
incarnation and verify that a pending outcome survives interrupted
delivery. Keep original device tickets valid for settling existing debt.

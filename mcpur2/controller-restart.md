# FM16.04 · Controller restart and retained outcomes

**A worker can lose the receipt after the consumer has already accepted
the result.** On restart, the worker rediscovers the pending attempt and
delivers the same result again. The retained consumer recognizes the
attempt, returns the same receipt and records no second effect. Admission
and final release remain blocked until the worker acknowledges that receipt.

## Reset boundary

The [restart module](src/restart.rs) puts the existing Fabric behind a
single protected machine interface. The worker holds an opaque credential.
The supervisor, object binding, pins, images, copy prefix, timeout state,
translation receipts, pending result and consumer survive a warm worker
restart. The worker cannot supply a replacement image or directly mutate
the inner Fabric through this interface.

| Input | Effect |
| --- | --- |
| Suspend | Block worker commands and endpoint processing. Independent policy may still request destruction. |
| Executor fence | The supervisor attests that the specific old execution has stopped. A stale fence cannot satisfy a later stop. CPU and DMA debts remain outstanding. |
| Resume | Require the same owner and a checked increment of the execution incarnation. Exhaustion leaves the worker fenced. Reject commands from the old credential. |
| Inspect | Recover the active key and phase, including outstanding acknowledgements or a pending outcome. |
| Endpoint final | Match the original work identity. A change of execution incarnation does not invalidate the ticket. |
| Deliver and acknowledge | Record one consumer effect per result. Acknowledgement retires the matching pending record and releases the admission gate. |

The attempt key contains machine identity, original generation, starting
placement epoch and attempt number. It stays stable across publication
and restart. An executor incarnation belongs to commands only. The sink
needs one retained result because this fixture admits only one unresolved
attempt at a time. Its record would be insufficient for out-of-order
completion of several attempts.

## Publication race

| Destruction during suspension before publication | Destruction during suspension after publication |
| --- | --- |
| ![FM15.07 abort leaves the source](../docs/images/fm1507-abort.png) | ![FM15.07 commit leaves the destination](../docs/images/fm1507-commit.png) |
| Resume rejects publication, scrubs the private side and records abort. | Resume preserves the new binding, waits for both receipts, scrubs the source and records commit. |

These [FM15.07 model screenshots](teardown.md#fm1507--migration-and-teardown-handoff)
illustrate the two orders. The [Rust replay](examples/restart.rs) injects
another restart after delivery on each path, checks that early release
fails and verifies that both images are clean after final destruction.

## Reproduce

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --example restart
python3 -B mcpur2/check-replay.py
```

The [archive](evidence/restart.txt) records 22 paths. For each CPU/DMA
settlement order the replay covers timeout with late success, failed copy,
interrupted verification and both invalidation orders with a fault at
each of three boundaries or no fault. It inserts a single restart before
or after every event, beginning with both writes already posted.

* All 304 single-restart schedules passed, including 22 lost receipts.
  Every restart preserved the Fabric image, protected progress and sink.
* Both additional destruction schedules passed with two restarts each.
* Controls rejected a stale stop, foreign machine credentials, foreign
  device tickets, wrong claimant, counter wrap and replay from a previous
  attempt. The suite passed 22 Rust tests. All 30 injected faults were
  caught, including ten targeting the restart boundary.

## Limits

These are deterministic Rust event boundaries with a trusted supervisor.
[FM16.05](executor-fence.md) adds a controller pipeline check to the
supervisor's fence input. No CPU pipeline or bus hardware generates
it yet. The replay defers endpoint events during suspension and supplies
them after resume. Hardware must retain or retry those events. The sink
and Fabric remain in memory and each protected transition is atomic.
Power loss, torn records, permanent claimant loss and replacement by a
different principal remain open. The worker restart does not implement
guest boot or establish exactly-once delivery to an external service.

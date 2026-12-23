# FM16.01 · Serialized placement replay

**First executable result.** The independent Rust Fabric fixture reproduced
all 46 request and intervention combinations from the two reference
probes. No request committed against a superseded binding. The experiment
serializes moves with one outstanding transaction. A busy move returns
Deferred without accepting or queueing an attempt. The harness explicitly
retries after a successful final. A revoked grant returns Refused.

This is the first slice of [FM16](migration-proof-plan.md#fm16--implementation-evidence).
The [library](src/lib.rs) and [replay executable](examples/replay.rs) run
on the developer's CPU. They do not boot a guest, execute Anka64
instructions or enable live migration in Anka. See [MCPUR2.02](cpu-smoke.md) for subsequent instruction execution.

## Reference and candidate

| Missed write | Write settled before copy |
| --- | --- |
| ![FM10 stale copy](../docs/images/fm10-stale.png) | ![FM10 correct baseline](../docs/images/fm10-valid.png) |

These [FM10 Graph Editor screenshots](object-migration.md) illustrate
the ordering rule. The Rust replay below checks it against physical
backing images. Its traces are the implementation evidence.

| Intervention | Cases | Reference observation | Independent fixture |
| --- | ---: | --- | --- |
| Stationary or manager controls | 8 | Old backing | Old backing, invalid lifecycle operations denied |
| Move after authorization before translation | 8 | New backing | Defer, finish at pinned address, retry |
| Move after preparation | 8 | Old physical effect despite new live binding | Defer, finish at pinned address, retry |
| Prepared move then revoke | 5 | Stale generation | Defer, then fault without effect |
| Device revoke, destroy or same-address reuse | 9 | Stale generation | Fault without effect. Hold storage through settlement, then clear before reuse |
| Move after completion | 8 | Old backing at completion | Publish after completion |

The [reference output](evidence/reference.txt) was captured with sibling
Anka at HEAD `10fc2d49808b5d142134bf22d43bb9dcfabef5ef` and rustc 1.98.1.
The working tree contained unrelated changes. The two ordinary control
tests passed. Both opt-in conformance tests failed, with five stale Fabric
effects and three stale device effects. These are injected host schedules.
The tests establish no guest path to trigger relocation.

The [candidate trace](evidence/serialized.txt) records 21 deferrals,
24 publications (16 retries and eight late moves) and 14 faulted requests
with a subsequent refusal check. Counts overlap. Each line identifies
port, length, intervention and offset. Each event records hexadecimal base,
generation, placement epoch, grant and ticket. The checker reads input
labels from the archive, verifies the exact matrix and derives expected
effects independently of the recorded reference outcome.

For example, a four-byte write at offset 8 prepares address 0x1008.
A move to 0x2000 is deferred. The final store changes bytes 8 through 11
and clears the overlapping tag. Only then can a retry copy the updated
image to 0x2000, advance the epoch and clear 0x1000. The reference probe
changes placement without copying. The candidate intentionally preserves
the logical contents and checks both complete backing images, including
guard bytes, initialization and tag bits.

The [device driver for the experiment](examples/replay/device.rs) advances
one descriptor across submit, prepare and commit ticks. RX and block read
supply 512 bytes. TX returns the captured frame. The replay checks for
early or duplicate completion. These endpoints model the relevant data
directions and timing, without the reference controllers' full queues,
delegation or interrupts. Manager controls exercise release and recreation
guards on a single preplaced object. There is no general placement manager.

## Reproduce

From the repository root, run the standalone tests separately from the
reference. The Python check copies only the crate and archived data into
a temporary directory, compares the trace and injects the original five faults and the FM16.02 controls into
temporary source copies. A compilation failure cannot satisfy a mutation.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --example replay
python3 -B mcpur2/check-replay.py
```

The controls remove busy deferral, epoch advancement, protected tags,
old-image clearing and pre-prepare revocation checking in turn.

To compare a new sibling revision, record its HEAD and local changes.
Run both root probes separately, including ignored tests. Inspect their
exit status and assertions before comparing the lines containing
` effect=` with the archive. Strip the test runner's `test NAME ... `
prefix. An upstream fix should change the expected comparison.

```sh
cargo test --locked --test fabric_placement -- --include-ignored --nocapture --test-threads=1
cargo test --locked --test device_placement -- --include-ignored --nocapture --test-threads=1
```

## Contract coverage and next experiment

This checks a subset of the [hardware map](hardware-contracts.md). There
is one implicit object and principal, two disjoint 4 KiB windows, synthetic
tag bits, a single port slot shared by all callers and synchronous final
effects. The fixture uses an exclusive Rust borrow and infallible in-memory
copy to collapse capture, copy, publication, implicit uncached acknowledgements
and scrub into one call. No reset can interrupt it. Recreated storage
gets a new generation and no inherited grant. The reference reuse probe
instead allocates a different object ID.

**[FM16.02 follow-up](concurrent-drain.md).** Split reply from final effect and give CPU and DMA
independent slots. Replay both issue orders and close races. Observe the
last posted write, separate invalidation receipts and stale tickets.
Withhold a final and require continued custody. Later evidence must cover
authenticated domains, copy failure, recovery service under contention,
controller reset and retained results. QEMU and RTL replay remain pending.

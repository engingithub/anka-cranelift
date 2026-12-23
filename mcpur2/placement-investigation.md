# Fabric investigation 01 · Placement changes during a transaction

**Reproduced on Anka b1c0b09.** In five deterministic schedules the
reference Fabric completed a transaction using the old physical address
after a successful move changed the object's translation. The test uses
one object and one domain. It demonstrates a mismatch at the Fabric API.
It does not establish that a guest can initiate the schedule, that storage
was reassigned, or that a running application has suffered data loss.

The [literature survey](hardware-fabric-survey.md) motivates an explicit
completion rule. The [MCPUR-2 plan](README.md) keeps these upstream checks
outside the standalone machine.

The [device and allocator follow-up](device-placement.md) reproduced the
mismatch with three controllers under explicit host intervention. No ordinary
hosted caller of live relocation was found in the reviewed paths.

## Reproduce from anka-cranelift

With the sibling Anka checkout, run the [reference probe](../tests/fabric_placement.rs).

```sh
cargo test --locked --test fabric_placement -- --include-ignored --nocapture --test-threads=1
```

At the reviewed revision this command **exits with a test failure**.
The normal suite runs the controls. The conformance assertion is opt-in
while Anka disagrees with the proposed rule. Remove the ignore attribute
once the contract and upstream implementation agree. Keep the expected
stale effect count at zero.

The fixture places a 64-byte memory object at 0x1000. The old and new
backings contain different byte patterns. A move changes the mapping
without copying bytes. The markers identify which physical storage was
observed. Requests start at object offset 8.

| Step | Expected or observed state |
| --- | --- |
| Submit and authorize | Valid object-relative grant |
| Advance to Prepared | Transaction records 0x1008 |
| Move to 0x2000 | A fresh translation returns 0x2008 |
| Advance to commit | Fabric reports Committed. Read data or changed bytes identify 0x1008 |

Each row below covers word read, word write, sealed instruction fetch,
13-byte DMA read and 13-byte DMA write. The harness checks both backing
regions including surrounding bytes. It checks returned data independently
of the transaction's recorded physical address.

| Schedule | Observed effect | Cases |
| --- | --- | ---: |
| No move | Original address | 5 passed |
| Move after authorization, before translation | New address | 5 passed |
| Move after translation, before commit | **Old address despite current mapping** | 5 failed |
| Same move followed by revocation before commit | StaleGeneration, no data or writes | 5 passed |
| Move after commit | Original address at time of commit | 5 passed |

These are manually advanced requests. The ordinary CPU read and write
helpers run the phases synchronously. The [NIC](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/nic.rs#L386)
and [block device](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/block.rs#L398)
advance transactions across ticks. The probe uses DMA request shapes
directly. It does not execute device drivers, demonstrate an overlapping
move in the hosted OS, or exercise the separate atomic exchange path.

## Why the earlier checks passed

1. [I3 and I5](https://github.com/engingithub/anka/blob/b1c0b09/theories/anka64_state_invariants.kleis#L116)
   separate physical placement from authority and model commit eligibility
   through generation equality. Moving an object legitimately preserves
   its grant. Those obligations do not test the currency of a translation.
2. [phase_translate](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1196)
   records the address. [move_object](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L299)
   updates placement without revoking the grant.
3. [validate_precommit](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1223)
   checks live authority and physical bounds using the stored address.
   Both spans fit RAM. Neither check establishes which span belongs to
   the object now. The commit uses the previously translated bytes.

## Candidate rule under test

A transaction may affect only the backing reserved for its object at
commit. A successful placement update must have a defined ordering with
respect to earlier transactions. Keep the capability generation independent
of movement so a fresh request can still use the grant.

| Option | Commitment | Remaining work |
| --- | --- | --- |
| Serialize or pin | Drain a conflicting request before acknowledging the move. Hold the binding through the final effect | Bound stalls, handle cancellation and specify update progress |
| Version and reject | Increment a protected placement version on every effective move. Reject stale prepared requests before effects | Define exhaustion and a retryable fault. Preserve fault ordering |
| Re-translate | Revalidate the full request against the new placement before issuing it | Establish copying semantics and exclude replay of partial device effects |

For the first standalone controller prefer serialization. For the reference
scheduler, version and reject is a candidate that permits a successful move
while a transaction waits. The probe currently requires the move to succeed.
A serialized implementation needs a separate test of deferred acknowledgement.
Testing address equality alone cannot distinguish a move away and back.

The [Kleis model](../theories/fabric_placement.kleis) explores the versioned
option. Run `python3 -B scripts/check-fabric-placement.py` with Kleis and Z3.
Seven obligations passed, three [false claims](../theories/fabric_placement_false_witnesses.kleis)
were disproved and six deliberate guard removals were detected. The model
uses mathematical integers, assumes trusted live authority, a stable
binding through commitment and non-reused versions, and reasons about a
single RAM request. It does not prove an implementation, liveness, finite
counter arithmetic, DMA ordering or MMIO rollback.

## Investigation queue

| Priority | Question | Evidence needed |
| --- | --- | --- |
| 1 | When does a move complete and who may request one? | [Lifecycle review complete](device-placement.md). Decide whether to support live relocation. Specify whether bytes migrate and when the old storage is reusable |
| 2 | Can a conflicting move or revoke starve? | Model two requesters, an outstanding transfer, backpressure, cancellation and acknowledgements. Check progress under explicit device assumptions |
| 3 | Can a lifetime or placement identifier repeat? | Test finite counters at exhaustion and moves away and back. Require drain or refusal before reuse |
| 4 | Which effects are irreversible? | Separate validation denial from downstream bus failure. Check atomic exchange, partial bursts, metadata updates and MMIO strobes |
| 5 | Where does requester identity originate? | Specify trusted CPU and DMA port bindings and access to management registers. Test independent grants for the same object |
| 6 | How do cached and translated paths observe changes? | Define invalidation and completion ordering for CPU fetch, QEMU translated blocks and DMA. Compare the uncached trace first |
| 7 | What does enforcement cost? | Measure controller latency, worst update delay and FPGA resources before adding ports or caches |

No Anka or QEMU implementation changes are part of this investigation.

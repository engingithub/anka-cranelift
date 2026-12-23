# Fabric investigation 02 · Who can move a live DMA buffer?

**Fabric knows about the move.** The test harness calls
[Fabric::move_object](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L299).
Fabric updates its own placement map. The prepared transaction still has
the earlier physical address. The NIC and disk controller issue requests
against an object. Neither moves the buffer on its own.

**Hosted reachability.** I found no ordinary hosted caller that relocates
an already placed DMA buffer on the paths reviewed at Anka b1c0b09.
The [first investigation](placement-investigation.md) established a mismatch
in the public transaction API. This investigation confirms that real
controller state machines can span the update when a trusted caller
explicitly requests it. It does not demonstrate a guest-triggered move,
a bug in Nano or silent data loss during normal OS operation.

## Which operations change the binding?

| Operation | Findings from the reference source |
| --- | --- |
| [Placement manager](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/placement.rs#L239) | Allocation rejects an already placed object. Release rejects a still-mapped owner. These checks prevent the move through this API at every phase. They do not count outstanding DMA requests. |
| [Direct placement](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L252) | Both first placement and replacement use this function. It checks overlap with other live objects but skips the same ID. It changes the mapping without copying bytes, updating the placement manager's reservation or draining transactions. |
| [Scheduled move](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1349) | The deterministic harness can invoke the same move between transaction phases. Other direct move calls found in the reviewed Anka64 sources were tests. The probes here call the method directly and assert success. |
| [System image](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/system_image.rs#L265) and [process start](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L1385) | These paths place fresh objects. A physical extent can be reused without moving the same live identity. |
| [Process reclamation](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L1960) | Checks native operation readiness, retires state and destroys owned stack and trap objects before returning extents. [Allocation](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L1251) scrubs recycled extents. The native readiness gate tracks operation custody. It does not establish a universal placement pin. |
| [Compiler stack reuse](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os/compiler_retry/admission.rs#L166) | After cleanup checks, retirement destroys the old object and creates a fresh one at the retained base. |
| [Developer runner](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/dev_runner.rs#L1034) | Teardown destroys the object before releasing its reservation. [Rollback](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L453) rejects an unpublished object with transaction history. |

This was a source review of direct calls, placement map updates and
selected lifecycles. It cannot exclude external library consumers or
future call paths. Recheck both placement entry points when Anka changes.

## Controller experiment

The [hosted kernel](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L2696)
ticks controllers after instruction commitment and during
[idle progress](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L2367).
The [NIC](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/nic.rs#L328)
and [block controller](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/block.rs#L355)
advance in-flight transactions one phase per tick.

The [controller probes](../tests/device_placement.rs) drive these controllers
directly with one request, 512 bytes and block latency one. Tick 1 authorizes,
tick 2 prepares and tick 3 completes. The test intervenes between ticks,
checks the controller completion, inspects both backing regions and checks
the actual transmit frame. It never calls Fabric advance directly.

| Intervention | NIC receive | NIC transmit | Disk read into RAM |
| --- | --- | --- | --- |
| Manager attempts second placement and early release | Both refused, normal completion | Same | Same |
| Move before translation | Writes new base | Sends new bytes | Writes new base |
| **Direct move after translation** | **Writes old base** | **Sends old bytes** | **Writes old base** |
| Revoke after translation | StaleGeneration | StaleGeneration | StaleGeneration |
| Destroy and release after translation | StaleGeneration | StaleGeneration | StaleGeneration |
| Destroy, release, scrub and initialize fresh ID at same base | Fresh bytes intact | No frame sent | Fresh bytes intact |
| Move after completion | Original write complete | Original bytes captured | Original write complete |

All three injected moves after translation returned success at the device
even though the current address was 0x2000 and the effect was at 0x1000.
The manager still reserved 0x1000. All 18 controls passed. In the reuse
cases the pending operation faulted with StaleGeneration. The safety
mechanism here is reauthorization against a retired identity. A live move
preserves that identity, so the same protection does not apply.

Run from the Cranelift repository root with the sibling Anka checkout.

```sh
cargo test --locked --test device_placement -- --nocapture
cargo test --locked --test device_placement -- --ignored --nocapture
```

The second command runs the known failing conformance assertion separately.
It expects zero stale completions and observes three. If live moves become
unsupported or deferred, update the fixture to check the refusal or delayed
acknowledgement instead of requiring a successful immediate move.

## Recommended contract for the first machine

The [compaction investigation](compaction.md) revises the initial
lifetime-fixed recommendation. Verify the [migration contract](migration-verification.md) before
implementing the first placement path. Enforce stability while
a binding is in use. Preserve the reference I3 principle that legitimate
movement does not change authority.

If live relocation is retained, coordinate both the allocator and Fabric.
Stop admitting new transfers for the object, drain or cancel old effects,
define who copies the data and protected metadata, update both reservations
and translation coherently, and only then acknowledge the move and release
the old extent. A placement version can reject stale prepared requests.
It cannot repair an already issued bus write or an obsolete reservation.
The next modeling question is whether this sequence can finish under
competing requests and device backpressure, including a stalled device.

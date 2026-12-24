# HI01 · Initial device authority through reset

**Retain the outstanding request until the device and Fabric can no
longer affect its buffer.** In today's Anka, dropping the submitting
handle leaves accepted DMA live. A process can die while a device still
owns work. The controller normally retires that work before the kernel
decides whether anyone can receive the result.

[Initial authority](HI01-initial-authority.md) explains why this matters
before provider contact. HB117 currently runs on host sockets. The
following trace covers Anka's existing driver and controller paths that
could support native startup. It does not claim HB117 already uses them.
Paths below start at `~/git/cee/anka/src/anka64` at `71c7841`.
[Inputs and passing tests](evidence/hi01/device.json) identify the working files.

## From the first handle to the last effect

| Stage | Authority and observable effect | Source |
| --- | --- | --- |
| Provision | The frame driver gets a registered NIC binding, RX/TX handle and separate RW memory handle for its bounce buffer. A distinct copy domain can access memory. The controller and generation identify the device. | `os/compiler_retry/service/frame_port.rs:50–80`, `os.rs:1562,1660,1741` |
| Preflight | Check the presented device and memory capabilities, rights, exact binding, span and capacity. Empty RX queue returns immediately. An actual zero-length frame completes without creating a Fabric transaction. | `os.rs:4662,5123,5315`, `nic.rs:226` |
| Accept | For nonempty transfers, derive a narrow request domain from the selected memory authority ID. Check object, generation, range and permissions. RX and block read write memory. TX reads memory. The older block entry with no authority ID uses ambient delegation. Keep the explicit path for startup. | `fabric.rs:953`, `nic.rs:226,293`, `block.rs:277` |
| Track | Bind the device object and generation to request slot and generation. Store requester slot and generation separately. Blocking calls retain IoWait and the saved event. Asynchronous block submission records a ticket. Both controllers require ticks. | `os.rs:4762,4826,4924,5241,5423` |
| Transfer | Controller submits an operation, Fabric authorizes, translates and rechecks authority, physical bounds and payload at commit. Only a committed TX read reaches the sink. An accepted RX frame has left the private queue and a fault does not put it back. | `fabric.rs:1176–1320`, `nic.rs:328–442`, `block.rs:355–447` |
| Retire | On terminal success or fault the controller destroys the request domain and queues a completion. Consuming it recycles the request slot with a new generation. A pending completion can survive after DMA authority is gone. | `nic.rs:398–460`, `block.rs:397–457` |
| Deliver | Kernel drains across controllers. Only the matching running requester incarnation and exact device/request key can receive the result. A blocked call gets status and applicable secondary value through checked trap return. An async entry retains status. A stale completion cannot wake a replacement process. | `os.rs:2696,2795–2871` |

## What cancellation means

- **Source capability dropped.** New submissions lose that handle.
  The accepted request has its own domain. The p92d and p93e4 tests
  confirm that accepted block, RX and TX work can still complete.
- **Process exits.** finish_process clears an event wait. Completion
  routing rejects a dead or recycled requester. Delegated peer death
  waits for matching nonterminal work across devices to end.
- **Socket cancelled.** `os/typed_socket.rs:174–190` discards endpoint
  queues and releases their storage. It supplies no device drain receipt.
- **Object revoked before commit.** A stale transfer faults at
  revalidation. A failed TX adds no output. A failed RX needs a fresh
  frame for a retry. A committed operation remains an effect even if
  its result has yet to reach the caller.

**Startup has a special accounting issue.** The direct memory install
at `os.rs:1590–1593` sets the optional delegation ID to None. The pair
counters in `nic.rs:493` and `block.rs:533` count only matching client
and driver delegations. Zero pair debt cannot certify that a directly
provisioned startup driver is idle. The existing frame helper checks
IoWait, autonomous work, pending completions and queued RX, then separately
takes committed TX output. Reuse these distinctions for driver shutdown.
A future physical transport also needs evidence covering downstream writes.

## Staged experiments

The [probe](../scripts/audit-hi01-device.py) adds four tests to disposable
copies of Anka's existing NIC and block test modules. No production code
is changed. The tick counts below describe the current Rust NIC fixture.

| Intervention | Observed result |
| --- | --- |
| Successful RX or object revocation after preparation | Each produced one completion and retired the DMA domain. The fault left the buffer unchanged. Both allowed a new granted buffer, a fresh frame and successful use of the next request generation. |
| Trusted test code removes the exact RX request domain after 0, 1 or 2 ticks and continues ticking | One DMA fault, no write, domain count returned to baseline. This exercises an internal Fabric operation. There is no guest cancellation interface in this experiment. |
| Same removal after 3 ticks | Success and the committed bytes remained. Withdrawing authority cannot undo the effect. |
| Drop NIC after preparation, retain Fabric, explicitly advance the saved transaction | A 64-byte write committed. The extra DMA domain remained live. |
| Drop block controller under the same conditions | A 512-byte write committed. The extra domain remained live. This probe uses the upstream legacy block fixture. |

The last two rows are deliberate tests of a proposed partial reset.
Rust does not spontaneously progress the transaction. The probe supplies
one additional Fabric advance to model outstanding work. No production
board reset was observed doing this. A cold machine that discards all
state needs its own evidence that no external device can still write.

## Reset contract to review in HI02

1. Close admission for the old binding and retain the exact outstanding
   work, including direct startup requests without a delegation ID.
2. Let accepted work drain or obtain an authenticated terminal disposition
   for it. Prevent old DMA, queued transmissions and downstream writes
   from crossing the reuse boundary. A timeout alone keeps resources
   quarantined.
3. Retire the request domain, preserve any committed outcome, reject
   stale delivery and drain the old completion path. Do not resend an
   uncertain provider reservation merely because its local reply was lost.
4. Scrub and reuse storage only after the last possible effect. Bind a
   replacement controller to a fresh incarnation. Old receipts and handles
   must fail even if local slot numbers repeat.

Reuse [FM15 hardware contracts](../mcpur2/hardware-contracts.md) and
[FM16.04 restart](../mcpur2/controller-restart.md). Their executor fence
leaves device tickets outstanding. They model migration and restart
separately from the Anka NIC and block controllers. The next missing
evidence is a retained inventory and fence across actual device replacement,
including direct and delegated requests, lost completions and late writes.
No new privileged operation has been selected.

## Reproduce

From anka-cranelift with cached dependencies, run

```sh
python3 -B scripts/audit-hi01-device.py > /tmp/hi01-device.json
diff -u docs/evidence/hi01/device.json /tmp/hi01-device.json
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --example executor --example restart
```

The staged suite passed 137 upstream tests and four added probes. Five
executor tests and four restart tests passed in MCPUR2. These results
cover bounded cases. They establish neither general deadlock freedom nor
native QEMU or FPGA reset conformance.

The [controller replacement investigation](HI01-replacement.md) maps the
FM15 and FM16 retention assumptions to these controller and kernel paths.

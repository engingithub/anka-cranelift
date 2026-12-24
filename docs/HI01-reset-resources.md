# HI01 · What must work before the first provider contact?

**At reset the machine must be able to execute one trusted startup path
in isolation.** That path must be able to authenticate the machine and
check the provider's answer while ordinary execution remains disabled.
The provider cannot authorize the first instruction needed to reach it.

This is a dependency analysis for an already enrolled installation.
[Enrollment, developer authority and first fetch](HI01-trusted-boot.md)
cover the other decisions. Keycloak authenticates the person during
setup. An installed reboot uses the machine credential with the enrollment
provider. The provider's independently maintained grant must already exist.
Neither a developer launch nor an interactive login supplies reset authority.

## Minimum by phase

The table describes proposed bounds for HI02 review. It leaves the physical
placement of each supplier open. Only the first row must be live on the
first instruction. Every later prerequisite must be reachable from that
starting state without relying on the workload it authorizes.

| Earliest use | Resource and permitted operation | Boundary on failure |
| --- | --- | --- |
| Reset | Platform trust anchor and fixed or authenticated startup code, valid supervisor PC, Fabric identity and mappings for RX text and private writable NX storage. Start with exclusive execution, other CPUs and DMA fenced, interrupts masked and a defined fault stop. | No unauthenticated fetch. Startup may initialize SP and a protected fault path before using them. No need for a running scheduler. |
| Select installation | Read an authenticated deployment selection and installation data, serialize access, verify the exact runtime and selected inputs. Keep protected scratch space for bounded parsing, hashing and TLS. | Reject substitutions, missing state or competing ownership. Disk contents alone cannot establish trust in their own hashes. |
| Establish freshness | Obtain independent entropy for nonces and TLS, credible wall time for validity checks, monotonic elapsed time and finite work limits. | Stop if unavailable or inconsistent. The first reply arrives too late to supply the time needed to authenticate that exchange. A repeating emulator seed or restored clock needs independent protection. |
| Authenticate peers | Use the enrolled certificate and its matching private key for the selected machine protocol. Verify provider CA, name and endpoint pin. Restrict key use to trusted startup and subsequent authorized checks. | No general signing service or key bytes in a guest handoff, logs or device buffers. The hosted worker currently reads a private file. A protected key handle is a native design option. |
| Contact provider | One bounded duplex route to the selected endpoint with timeout and cancellation. If using DMA, limit access to dedicated transport buffers and drain or fence before reuse. | Treat transport bytes as untrusted. An outage, stale answer or scope mismatch leaves workload dispatch closed. |
| After successful inspection | Persist fresh attempt intent before requesting reservation. Preserve the provider's serial, version and budget outside local snapshot rollback. | A local write failure stops reservation. A lost reply after sending a mutation is uncertain. Retain evidence and reconcile before retry. |

The last row is deliberately later. A durable intent writer is needed to
**reserve** under HB117. The first **inspection** needs no such write.
Hosted TLS still uses temporary writable storage for a certificate, and
the worker takes a local lock. A native implementation can supply those
functions differently. HB117 also checks both images before connecting.
Moving those checks later would change observable behavior and needs
upstream review. No minimum RAM size follows from the protocol alone.

## Evidence from the current Anka implementation

Paths below are relative to `~/git/cee/anka` at `71c7841`. The scripts
and Rust source digests match the [HI01 inputs](evidence/hi01/65c193f/default.json).
The userspace tree has since changed, including uchar support. This probe
pins just the scripts it executes and leaves the earlier inventory intact.

1. `src/anka64/hosted_boot/ipc.rs::Pipe::open` obtains a nonzero 32-byte
   nonce from the host and starts the embedded worker with private pipes.
   The parent bounds the initial response to 15 seconds and the dialogue
   to 120 seconds. The initial response already includes a reservation.
2. `scripts/setup/boot_worker.py:25–85` relies on trusted ownership
   checks in `login.trusted_path` and bounded reads in `hosted.read_file`.
   It locks installation.json, validates boot.json, runtime selection,
   receipt, holder certificate, machine key and CA. It reads both artifact
   records, hashes both envelopes and checks two dependencies. Full Rust
   ledger verification comes later. The profile bounds each image at
   2 MiB. These are hosted limits, not board memory allocations.
3. `Session.check/request/check_selection` bounds each RPC to at most five
   wall-clock seconds within the overall budget. The worker checks file
   identity, clock progression and remaining work. TLS authenticates the
   peers. Framing in `scripts/enrollment_provider/common.py:127–132`
   caps each payload at 65,536 bytes. Selection, nonce, request digest,
   observation interval and grant scope bind the answer. Both reply
   flags for boot authorization and live admission must still be false.
4. `scripts/enrollment_provider/boot_authority.py:110–145` returns the
   current grant on inspection before the durable work debit. The worker
   creates a fresh incarnation and persists intent for the next serial
   before reservation. Reservation spends work and an attempt allowance.
   Consumption is separate. A reservation alone cannot start the workload.

## The transport gap

`validate` accepts only 127.0.0.1 or ::1 and TLS name `localhost`.
Today the worker and provider can share a host network namespace.
Guest loopback reaches the guest itself. A QEMU guest cannot use that
address to reach a host listener directly, and an FPGA has no implicit
host listener. DNS and a general-purpose network stack are unnecessary
for this specific address selection.

Two options merit upstream comparison. A narrowly scoped byte relay could
preserve end-to-end machine TLS and the existing local endpoint identity
if trusted startup supplies the local route. Alternatively, Anka could
define a separately authenticated deployment profile for a reachable
network endpoint with its own validated name and pin. Both require an
explicit route at startup, bounded failure and independent provider state.
No relay should terminate machine authentication or supply a boot verdict.
No profile change or transport has been accepted here.

`src/anka64/hosted_boot.rs:77–88` opens the worker before
`RestartGuest::open` and the stored download transport. The existing
`os/compiler_retry/service/frame_port.rs:49–80` driver path provisions
Fabric objects, seals driver text, boots a kernel with BootInfo, then
installs NIC rights and a bounded RW buffer capability. `os.rs:751,2136`
shows that BootInfo describes an already provisioned image, grants and
maps. Calling this path presupposes a trusted producer of those resources.
Reuse the existing driver logic where applicable. Document who supplies
its first rights before counting it as a pre-authorization transport.

[ROM3](adr/0007-development-handoff.md) demonstrates masked startup with
a private stack bank, initial SP zero and a read-only table. It accepts
operator-selected development text. Sealing alone establishes no publisher
identity. Neither that table nor the experimental resource port establishes
installed trust. Fabric enforces access in hardware. Startup software
performs protocol and policy checks. MCPUR2, QEMU and FPGA must agree on
the same boundary.

## Reproduce the boundary checks

From anka-cranelift with local loopback available, run

```sh
python3 -B scripts/audit-hi01-reset.py --loopback > /tmp/hi01-reset.json
diff -u docs/evidence/hi01/reset.json /tmp/hi01-reset.json
```

The [probe](../scripts/audit-hi01-reset.py) stages the pinned scripts in a
temporary directory and uses Anka's test_boot.Checks enrollment fixture,
temporary certificates, real local mTLS and SQLite. Observations begin
after fixture provisioning. No live installation or external login is used.

| Cases | Observed boundary |
| --- | --- |
| 13 individual read failures, zero nonce, wall clock rollback | No request or connection attempt |
| Simulated connection refusal | Inspection attempted, no selection returned |
| Injected intent write error | Authenticated selection returned, no reservation request |
| Control | Two connections, matching intent before reserve, slot reserved, work and attempts left each decreased by one |

All 17 failures left the provider state unchanged. No case consumed a
ticket or reopened the browser. Two runs produced identical [evidence](evidence/hi01/reset.json).
The probe observes method entry and successful replies. It does not test
power loss, hardware isolation, entropy quality, production root ownership,
native TLS or successful native boot.

## Remaining HI01 work

Trace the producer of each initial map and device grant through reset,
fault and retry. Identify how the machine fences pending I/O, protects
freshness across snapshot restore and hands continuing checks to the
kernel without widening credential access. Then examine first dispatch
under preemption and the separate user-session handoff. HI02 must classify
the suppliers before proposing any privileged interface.

The [initial authority audit](HI01-initial-authority.md) traces the current
producers of mappings, device handles and protected process state.

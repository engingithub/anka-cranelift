# HI01 · Which state survives each reset?

**The deciding question is what can still act after reset.** If an old
writer can reach memory, keep its authority record and the affected
storage under protected control until settlement or proven isolation.
If a caller can still receive a result, preserve the outcome and its
delivery history. These obligations end independently.

This extends the [controller replacement tests](HI01-replacement.md).
The following matrix is a proposed allocation for HI02. It reuses the
existing models. No new reset instruction or board ABI is implied.

## Minimum state by reset boundary

| Failure boundary | State that must remain trustworthy outside the failed component | What may be discarded and how to restart |
| --- | --- | --- |
| Driver process exits or restarts, kernel and device live | Fabric retains the accepted DMA authority, object generation, placement, span and transaction. The controller retains queued data, request generation and completion. The kernel retains the binding, original requester incarnation, delegation if present, blocked event or async ledger and ownership of cleanup. | Discard driver registers and revoke submission handles. Keep the old binding for drain. Give the replacement a fresh process identity and explicitly delegated rights. Deliver only to the matching live requester or record a trusted dead-requester disposition. |
| Controller or command worker reset, Fabric and kernel live | Retain accepted work **before** transaction creation, outstanding device and bus effects, original tickets, pinned ranges and result evidence. Keep the admission gate, execution incarnation, pending notifications, acknowledgements and isolation evidence outside that reset. For migration also retain publication side, copy progress, invalidations, scrub and charges. | Discard a worker pipeline only after its commands are drained or accounted for. Fence the old execution before changing worker incarnation. A physical controller that loses its queue needs an independent retained record or path isolation. Stop new submissions on the old binding. |
| One CPU resets, Fabric and devices live | Keep the CPU agent incarnation, outstanding stores, atomics, writebacks and DMA, event ownership and result obligations in surviving state. Preserve memory objects, protected tags, grant and map generations, allocator ownership, translation scope and device bindings. A surviving supervisor must own recovery. | Reset the core into trusted startup with interrupts masked. Invalidate stale translations and fence old stores before reuse. Resume only from an authenticated, complete checkpoint. Otherwise terminate or quarantine the affected context. If the only kernel recovery owner was lost, escalate to machine recovery. |
| Whole machine warm reset, RAM or external agents survive | Preserve the uncertain physical ranges and outstanding effects in a reset-isolated component, or contain the entire affected path until an independent fence covers it. Preserve external authority history and durable installation state. | Start a new installed boot. Hold CPU and device traffic closed until prior effects settle. Rebuild mappings and capabilities from trusted inputs. Scrub retained memory and protected metadata before reassignment. An empty registry supplies no proof about a surviving device. |
| Whole machine cold start after verified loss of all local effects | Preserve or reprovision the platform trust root, installation selection, machine credential and enrollment, durable attempt evidence and independent provider history. Reestablish trustworthy time, entropy and a fresh boot identity. External peers may still have committed effects. | Local volatile queues, CPU images, domains and translation caches can be discarded if no stale reference or write can cross the boundary. Initialize memory and tags before exposure. Do not inherit a boot latch, live user session or permission to replay an uncertain operation. |

“Survive” means that a trusted owner can establish the relevant fact.
A surviving kernel can keep its wait ledger in protected RAM. Hardware
must enforce isolation and prevent stale effects. The provider keeps
durable attempt history independently. This does not require nonvolatile
storage for every register or a full OS process table in Fabric.

## Reuse existing contracts

### Driver death and controller interruption

Anka's `anka_multi_device_routing.kleis` DEVROUTE-6–14 and
`anka_multi_request_quiescence.kleis` explain why controller-local
handles can repeat and peer death must wait for delegated work. Direct
boot requests may have no delegation. Their retirement needs the actual
binding and outstanding request list.

[FM15.02](../theories/teardown_identity.kleis) TI03–08 preserves the
original work identity through revocation. [FM15.04](../theories/teardown_reclamation.kleis)
RC03–09 requires settled queues, posted and downstream effects and
visibility before release. Forced isolation also needs the correct ticket,
scope and blocked submissions. Reclamation adds CPU and DMA invalidation,
last reference and visible scrub of bytes, initialization and tags.

[FM15.07](../theories/teardown_handoff.kleis) TH05–07 separates a fresh
execution incarnation from the original attempt and result. The
[FM16 restart implementation](../mcpur2/src/restart.rs) explicitly keeps
the supervisor, Fabric, endpoint records and sink powered. Its
[retained inbox](../mcpur2/src/restart/inbox.rs) handles endpoint finals
while the worker is stopped. Busy leaves ownership with the producer.
The reset scope must also protect that producer until it transfers custody.
A reset that erases both copies falls outside the model.

[![FM15.07 Graph Editor view of the publication and reset race](images/fm1507.png)](../mcpur2/teardown.md#fm1507--migration-and-teardown-handoff)

A completion can be lost after the bytes commit. Preserve the terminal
status, length and delivery identity until acknowledged. A lost receipt
allows redelivery of the same result. It gives no permission to repeat
the device operation. A timeout alone cannot release storage. If evidence
is lost, retain the uncertain scope even if that blocks progress.

### CPU recovery and resumption

[SH01](../theories/kernel_entry.kleis) distinguishes reset requested
from critical stop. [SH03](../theories/trap_entry.kleis) TE14–15 covers
the privileged tuple and the first stack write. [SH04](../theories/trap_return.kleis)
TR10–19 requires atomic validated return and image consumption.
Anka's `anka107_pointer_events.kleis` tracks protected event restoration.
These are precise transition contracts. A reset during an arbitrary
instruction does not automatically supply a precise saved image.

[![SH04 Graph Editor quarantine on a failed return](images/trap-return-quarantine.png)](../theories/graph-editor/trap_return.kleis)

If resumption is required, preserve PC, SP, registers, flags, privilege,
domain, map, interrupt mask and pending events, protected pointer kinds
and tags, activation frames, return stack, saved event ownership and any
unconsumed syscall result. Preserve the phase between CALL and PFRAME
and between PUNFRAME and RET. Revalidate generations and bind the image
to the live boot. The [MCPUR2 switch fixture](../mcpur2/src/boot/entry/protected/linked/switch.rs)
checks these intermediate call phases and compares a saved snapshot
against a still-live context. It cannot reconstruct a destroyed core.
If an irreversible operation may have committed, recover its outcome
before retrying or terminating the context.

### Machine restart and external state

In Anka, `src/anka64/authority_persistence.rs:153–174` makes BootLatch
volatile. The restart test in `authority_persistence/tests.rs:122`
requires a new challenge and reservation and rejects the old boot context.
`anka109_reboot.kleis` assumes challenge freshness across snapshots.
`anka110_boot_identity.kleis` binds full identities.
`anka110_hosted_boot.kleis` fences a pending reservation on the modeled
restart while preserving consumption, sequence and spent work.
`anka110_persistence_protocol.kleis` distinguishes recovering the exact
durable outcome from issuing another operation. These model assumptions
need concrete reset-independent suppliers. Restoring a VM snapshot
cannot roll back the external provider.

Reenter the [installed boot sequence](HI01-trusted-boot.md) under machine
authority. Reconcile uncertain reservations and consumed attempts with
the provider. Preserve its version, serial, grant status, budget and
attempt disposition. Enrollment through Keycloak and subsequent terminal
login remain separate. A restored Keycloak database cannot reconstruct
this history.

## Consequences for the three machines

- **MCPUR2.** [Board reset](../mcpur2/src/boot.rs) validates provisioned
  banks and incarnation. FM16 keeps a separate worker recovery model.
  Its process-local machine counter cannot establish freshness across
  host restarts. There is no demonstrated full-machine warm restart.
- **QEMU.** At anka-qemu `a9f19c3`, standalone
  `qemu/standalone/hw/anka64/test.c:118–138` rejects a second board
  reset. Overlay `qemu/overlay/target/anka64/cpu.c:21–30` preserves the
  board binding while clearing a CPU prefix. The overlay board also
  rejects repeated protected or kernel starts. Neither path demonstrates
  physical drain or snapshot recovery. Test the standalone machine with
  separate CPU, controller and board reset events before claiming support.
- **FPGA.** Identify which clocks, RAM, interconnect queues, device
  engines and external bridges continue operating at each reset. Put
  the admission gate, retained work and fence evidence beyond the failed
  reset domain or require an independently witnessed full-path stop.
  A CPU reset signal cannot certify downstream completion. No RTL
  conformance is claimed.

## Next acceptance checks

Inject each reset before submission, after acceptance, after translation,
after commit, after dequeue and after delivery before acknowledgement.
Reuse the [replacement probes](../scripts/audit-hi01-replacement.py) for
the old/new binding and delayed write schedules. Check direct and
delegated buffers, dead requesters, retained and missing evidence,
and a second reset during recovery. Require no stale write after release,
no duplicate external action, no wake of a reused slot and no user fetch
with a stale boot identity. A missing fence must leave the scope closed.
Record containment separately from successful recovery.

## Reproduction and evidence

The [audit script](../scripts/audit-hi01-reset-domains.py) invokes existing
Kleis checks, editor arc comparisons and the FM15.07 search. It stages
the current Anka theories with the local Kleis standard library. No new
Petri net was required.

| Check | Result |
| --- | --- |
| [13 Kleis models](evidence/hi01/reset-domains.json) | 389 positive examples passed and 288 deliberate false witnesses were disproved |
| Editor markings and named edges | SH03 10/15, SH04 8/11, FM15.04 9/10, FM15.07 7/7 |
| FM15.07 product | 7,425 states, 14,831 edges, 162 ends, 18 reset positions and seven damaged checkpoints rejected |
| [Anka Rust tests](evidence/hi01/reset-domains-anka.json) | 31 passed, including lost acknowledgement, crash before commit, fresh challenge, stale requester and protected block completion |
| MCPUR2 | 70 library tests and 14 executor, restart and inbox tests passed |

Run from anka-cranelift with the sibling Anka and Kleis trees available.
The output directory must be fresh.

```sh
out=$(mktemp -d)
python3 -B scripts/audit-hi01-reset-domains.py --output "$out/models.json"
diff -u docs/evidence/hi01/reset-domains.json "$out/models.json"
python3 -B -c 'import runpy; runpy.run_path("scripts/audit-hi01-initial-authority.py")["run"]([],["t2_restart_requires_new_challenge","t2_lost_ack","t2_crash_before_commit","t2_boot_rejects","hb110_boot_record_","p92f5_","p93b4_","p107_event_protected_block"])' > "$out/anka.json"
diff -u docs/evidence/hi01/reset-domains-anka.json "$out/anka.json"
CARGO_TARGET_DIR="$out/build" cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --lib --example executor --example inbox --example restart
```

The input digests for Anka scripts and theories changed since the
replacement audit during upstream bit-field work. The Rust source digest
matched. The new evidence records current inputs separately. The models
establish conditional outcomes under their assumptions. Their individual
state counts cannot be combined into a whole-machine reset proof.

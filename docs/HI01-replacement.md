# HI01 · Controller replacement and retained DMA

**Keep the old device binding responsible for accepted work until every
possible write has settled. Keep its terminal results until the kernel
acknowledges them.** These two obligations can end at different times.
The [device audit](HI01-device.md) traced ordinary execution. Here we check
where Anka can supply the evidence assumed by the existing Kleis and Petri
net models.

## What the existing models already establish

| Evidence | Application to actual controllers |
| --- | --- |
| Anka `theories/anka_multi_device_routing.kleis` DEVROUTE-6–14 and `anka93e4_finite_nic_dma.kleis` NIC93E4-12–19 | Equal local handles on distinct bindings can be routed correctly. Pair counts cover matching nonterminal delegations. Terminal DMA contributes zero pair work even while notification is pending. |
| [FM15.01 lifecycle](../theories/teardown_lifecycle.kleis) and [FM15.02 identity](../theories/teardown_identity.kleis) TI03–08 | Original work identity survives revocation. Retire once against the original ticket. A new controller incarnation must not relabel old work. |
| [FM15.04 reclamation](../theories/teardown_reclamation.kleis) and [editor net](../theories/graph-editor/teardown_reclamation.kleis) | Require queue, posted and downstream settlement and visibility. Forced isolation also blocks submissions across the affected scope. Reclamation adds both invalidations, no remaining references and confirmed scrub. |
| [FM15.07 handoff](../theories/teardown_handoff.kleis) TH05–07 and [editor net](../theories/graph-editor/teardown_handoff.kleis) | The model assumes a protected record updated atomically with each effect. Fence the old worker, authenticate the claimant, change execution incarnation and retain the decision and outstanding work. |
| [FM16 restart](../mcpur2/controller-restart.md) and [endpoint replay](../mcpur2/endpoint-replay.md) | Retain results through acknowledgement loss. The endpoint keeps a refused event on Busy. Buffered transfers custody. Replay consumes evidence in order. The executor fence leaves outstanding DMA live. |

[![Existing FM15.04 Kleis Graph Editor view of the reclamation join](images/fm1504.png)](../mcpur2/teardown.md#fm1504--physical-isolation-and-safe-reclamation)

The graph shows the existing reclamation model. It abstracts the origin
of receipts. It does not certify that a particular NIC supplies one.

## Where the current implementation keeps state

Upstream paths start at `~/git/cee/anka/src/anka64` at `71c7841`.
The [staged input digests](evidence/hi01/replacement.json) match the device audit.

- `os.rs:1025–1090` identifies a registered device by object and generation.
  Registration adds a controller. The audited registry has no complete
  hot-replacement transition. A replacement can start its local request
  counter at the same value as the old one.
- `nic.rs:108–157` and `block.rs:170–210` hold accepted but unsubmitted
  work and its narrow domain inside controller slots. Once submitted,
  the slot links the Fabric transaction index to the requester and its
  delegation. The Fabric transaction alone cannot recover a queued RX
  frame or reconstruct the full kernel delivery obligation.
- At terminal progress the controller destroys the DMA domain and queues
  a completion. `os.rs:2795–2871` consumes that entry, qualifies its handle
  with the registry binding, then updates the matching waiting process
  or asynchronous ledger. Ordinary execution has an exclusive kernel
  borrow. There is no independent retained acknowledgement in this path.
- The protected migration result sink in
  [restart.rs](../mcpur2/src/restart.rs) and the
  [retained inbox](../mcpur2/src/restart/inbox.rs) are precedents for the
  missing handoff. Their current types and capacities model migration.
  They are not connected to the Anka device registry.

## Four targeted probes at the model boundary

The [staged tests](../scripts/audit-hi01-replacement.py) exercise existing
Anka syscall fixtures and controllers. Registering another device while
retaining the old one models coexistence. The tests impose admission
closure by issuing no further requests to the old device. They do not
implement an enforced close or real hot unplug.

| Experiment | Observation |
| --- | --- |
| Register a fresh NIC after 0, 1, 2 or 3 ticks of direct RX. Continue servicing the old binding. | Each schedule produced one old completion and none on the new NIC. Draining twice left no wait or event frame and returned the correct length. DMA domain count returned to baseline. A missed interrupt is recoverable while the queue survives. |
| Discard the completed NIC envelope before routing. | The bytes were present and the DMA domain had retired. After eight additional ticks and drains, the original wait and event frame remained. |
| Retain or discard the asynchronous block completion before routing. | In both cases the delegated pair count was already zero. Only the retained completion populated the kernel ledger. This separates physical quiescence from result delivery. |
| Delay an old block write and let a second device finish first. Both use the same local handle on distinct bindings. | The correct ledger entry completed first. With a shared 512-byte target the new 0xbb bytes became 0xaa when the old request finished. With a separate target the new bytes stayed 0xbb. Both requests eventually retired. |

The two discarded-envelope cases inject loss explicitly at the consumer
boundary. They do not demonstrate interruption inside the current exclusive
Rust call or prove an infinite wait. The delayed write uses independently
advanced controllers and two authorized writes. It demonstrates the cost of
premature reuse even when completion routing is correct.

## Apply the existing contract

1. **At admission**, reserve protected tracking and result capacity outside
   the replaceable worker before acknowledging acceptance. Bind the original
   device and request generations, requester incarnation, optional delegation,
   operation, memory object generation, placement epoch, span, DMA domain
   and transaction identity when available. Preserve accepted payload or a
   trusted way to terminate it. Include directly provisioned boot requests.
2. **At replacement**, close admission on the old binding. Retain that
   binding for drain and issue the new controller a fresh one. Where the
   old engine still works, continue servicing it. Otherwise require the
   FM15 isolation evidence. Separate buffers permit independent progress
   only when the old device cannot reach them. Missing evidence keeps the
   old span quarantined and charged.
3. **At completion**, transfer custody atomically to a protected result
   sink before releasing the last controller copy. Preserve operation,
   status and secondary result. Key delivery by the full original identity.
   A repeated delivery returns the previous receipt. A dead requester
   requires a trusted terminal disposition without waking a reused slot.
   Retrying a receipt must never resubmit DMA or retransmit a packet.
4. **At reuse**, distinguish an already reported outcome from a late
   physical final. Settle that final once without another reply. Confirm
   the affected path is quiet before reassigning storage. Apply FM15.04
   when destroying and recreating the extent. A lost outcome with no
   surviving witness remains unknown. Never infer success from idle state.

The next HI01 question is which components actually survive each reset
domain. For each board, identify where the old binding, pending request,
downstream fence and consumer receipt live when a driver, controller,
CPU or entire machine resets. Reuse the existing proofs where their
assumptions hold. HI02 can then classify the missing suppliers. No new
ISA, retained storage format or physical reset guarantee follows from
these experiments.

## Reproduce

Run from anka-cranelift with Kleis and cached Rust dependencies.

```sh
for model in lifecycle identity reclamation handoff
do
    python3 -B "scripts/check-teardown-$model.py" || exit 1
done
python3 -B mcpur2/check-replay.py
python3 -B scripts/audit-hi01-replacement.py > /tmp/hi01-replacement.json
diff -u docs/evidence/hi01/replacement.json /tmp/hi01-replacement.json
```

The four FM15 checks exercised 32 obligations and detected 64 mutations.
The lifecycle, reclamation and handoff editor slices had 8, 9 and 7
markings respectively. The separate handoff product reproduced 7,425
states and 14,831 edges. FM16 replay included 304 single-restart schedules
with 22 lost acknowledgements and 144 double-stop schedules with 288
retained events. The Anka suite passed 43 existing tests and four probes.

The [reset-domain audit](HI01-reset-domains.md) identifies which owners
must survive driver, controller, CPU and machine resets.

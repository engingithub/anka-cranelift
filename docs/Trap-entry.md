# SH03 · Atomic TRAP entry and caller preservation

**Design decision under test.** Freeze the caller, save a complete protected
image, then switch the entire execution context in one architectural step.
The first supervisor instruction must fetch and use its stack without
depending on the caller's permissions or stack pointer.

The [SH02 experiments](Kernel-authority.md#finding) showed why a domain
switch alone breaks ERET. SH03 follows a synchronous user TRAP through the
first supervisor stack write. The Rust reference still implements hosted
entry. The [standalone kernel boot milestone](Anka64-self-hosting.md#delivery-sequence)
remains open.

[![Kleis Petri net showing the six entry stages, six failure transitions, and the choice at the first stack store](images/trap-entry.png)](images/trap-entry.png)

*Figure 1. The upper path carries the reservation, caller image and kernel
bank. The center path reaches service. Downward transitions inject failures.
At S8 the vector has been fetched. The explorer offers the two possible
outcomes of the first stack write. The canvas still shows the initial token
because browsing the search results does not advance playback. Open the
image for full resolution.*

## SH03.1 · What the reference machine does

The [CPU probes](../tests/trap_entry.rs) run an encoded TRAP at address 0.
Its continuation is at 4. A vector at 8 executes a store of R0 to SP − 8
followed by ERET. The harness sets SP to 8192, fills R0 with ones and
posts a timer interrupt after entry. There is no host syscall dispatch.

| Caller mapping | Observed on Anka `b1c0b09` |
| --- | --- |
| Writable caller stack | The supervisor writes eight bytes of `0xff` into the caller's memory at 8184. ERET resumes at 4 with interrupts enabled and the timer still pending. |
| Same SP, mapping absent | The store raises `TranslationFault`. The bytes remain zero, PC is 8, interrupts remain masked, and one event and the timer remain pending. |

Both probes use the public legacy core. They demonstrate why a vector that
only executes HALT cannot validate the stack. The protected profile has
additional frame and pointer checks. Its existing event tests exercise
restoration, nesting, identity, replay rejection and scalar results. Neither
profile demonstrates the proposed standalone bank switch.

### Capture the issuing PC before switching maps

The [MCPUR2.03 probe](../tests/mcpur_differential.rs) named
`fabric_offset_is_not_a_trap_pc` maps a read-only object at virtual
address `0x8000`. A fetch at `0x8004` fails with WrongPermission.
The core retains PC `0x8004`. Fabric reports object offset 4 and
`pc = None`. Using that offset as the saved PC would redirect a retry
to virtual address 4. The zero-based smoke image hides this difference.

Capture the architectural PC from the issuing context before advancing
or replacing it. Bind it to that context and the event identity. Keep
the object, offset and access cause as separate diagnostics. For a
restartable synchronous fault preserve the faulting PC. For a retired
explicit TRAP compute the checked PC + 4 continuation. For an interrupt
preserve the interrupted continuation. Never infer a continuation from
the handler map or a missing Fabric field. ERET must validate the
selected continuation in the saved caller map before publication.

### State inventory

Source paths are relative to `anka/src/anka64`. The inventory covers
`Anka64Core` in `core.rs:198–280`, the saved images at `core.rs:43–62`,
`EventFrame` and `ReturnAuthority` in `state.rs` and `FrameState` in
`pointer_frames.rs:314–334`.

| State | Current behavior | Standalone requirement |
| --- | --- | --- |
| PC, cause, privilege, interrupt enable | TRAP saves PC + 4. Asynchronous delivery saves the interrupted PC. Both mask delivery. | Reject invalid continuation arithmetic. Keep the exact event cause and prior mask. |
| R0–R15 including SP, flags Z/N/C/V and halted state | Protected mode copies the words and flags. Live register values remain available at entry. | Freeze all caller words and flags. Install private SP and clean handler scratch and flags. |
| Six register pointer kinds | Entry clears live kinds. Protected images retain the caller kinds. | Save words and tags together. Integer contents alone must never grant pointer authority. |
| Return authority and pointer frames | Protected entry moves the return stack and frame state into the image. | Preserve object generations, call targets, code and stack bindings, bounds, cursor, active scopes, pending entry, call state and launcher authority. Start with independent handler state. |
| Literal and static scopes and pointer tables, string cursor, heap owner | These are core fields outside `EventRegisterImage`. | Bank or gate access to these roots. Saving the register file alone leaves implicit authority unaccounted for. |
| Agent, domain, address map, trap vector | Entry redirects PC while retaining caller mappings, domain and agent. | Select the authenticated K map, domain and CPU binding together. Keep the vector descriptor outside user control. |
| Context ID, event sequence, profile, headers, saved images and result lanes | Private records bind a public header to a context and domain. Protected syscall results have explicit export rules. | Protect depth, event identity, profile and result-consumed state. Reject exhausted IDs. Never restore the event counter from the caller. |
| Pending timer and device bits, arbitration turn | Live per-source state coalesces events. | Keep arrivals live during masking. A synchronous TRAP must not arbitrarily acknowledge a source or roll back the turn. |
| Outstanding memory effects | `core/addressing.rs` resolves ranges. `fabric.rs` authorizes, translates and commits transactions. | Drain older CPU effects before publication. DMA must keep its original authority. Prove queue progress separately. |

## SH03.2 · Logical layout

The layout defines ownership and validation. Byte offsets, RAM placement,
cycle count and instruction encoding are open implementation choices.

| Protected record | Fields and lifetime |
| --- | --- |
| Boot descriptor | Version and incarnation, kernel domain and map identities, CPU binding, aligned vector and sealed code generation, stack object and generation, bounds and initial SP, handler context roots and entry storage. Install under SH02 before admitting user execution. |
| Reservation | Core, slot, event ID and owning context incarnation. Only this entry may write its private staging area. A busy slot belongs to its prior owner. |
| Sealed caller image | Header, saved U domain and map incarnations, context and event identities, protected profile, register and authority state from the inventory, expected handler identity and empty result lanes. Mark complete only after successful capture. |
| Live selector | One commit decision selects the whole U or K tuple. An independent issue gate blocks execution while frozen or failed. The descriptor and saved image must agree at commit. |

U denotes the caller and K the supervisor. The selector is a proposed
hardware abstraction. A processor may take several private steps so long
as no instruction, memory transaction, interrupt handler or debug resume
observes a mixed tuple. A failed handoff disables normal issue. It does
not authorize the caller to resume.

## SH03.3–4 · Transition and fault contract

| Phase | Successful action | Failure outcome |
| --- | --- | --- |
| 0 Frozen | Reserve a free slot and a valid event ID. Check the decoded TRAP continuation. | `no_slot` leaves any older owner intact. No new image. |
| 1 Reserved | Capture the frozen caller and seal the image. | `copy_fault` scrubs partial storage and releases this reservation. |
| 2 Captured | Preflight the SH02 descriptor, mappings, generation, grants, stack and CPU binding. | `invalid` quarantines the complete image. |
| 3 Checked | Revalidate incarnation, completeness, quiescence and resources. Publish K atomically with interrupts masked. | `changed` inhibits publication and retains the image. |
| 4 Fetch | Fetch the trusted first instruction through Fabric under K. | `fetch_fault` disables normal issue, withdraws K and retains the image. |
| 5 Stack | Authorize and commit the entire first stack word under K. | `stack_fault` commits no bytes, withdraws K and retains the image. |
| 6 Service | Hand off with K active and the complete caller image protected. | Service and return are outside this net. |

The two failure exits map to [SH01 emergency](Kernel-entry.md) with or
without a saved frame. They do not assume that rescue code can run.

![Kleis explorer showing the quarantined caller image, with only the observation transition enabled](images/trap-entry-quarantine.png)

*Figure 2. From S8, choosing `stack_fault` reaches S6 with `quarantine = 1`
and `image = 1`. The bank token is gone. The panel displays the shortest
path through `invalid` because both failures reach the same marking. Keep
the action trace when diagnosing the cause.*

## SH03.5–6 · Formal checks and reproduction

The [Kleis theory](../theories/trap_entry.kleis) imports SH02. The
[editor net](../theories/graph-editor/trap_entry.kleis) represents both
outcomes of each stage. The [checker](../scripts/check-trap-entry.py)
compares named successors and resource tokens with an independent phase
table. Three observation transitions collect outcomes at one editor sink.
They have no CPU effect and do not reclaim quarantined storage.

```sh
python3 -B scripts/check-trap-entry.py
cargo test --locked
(cd ../anka && cargo test --locked --lib p107_event_)
```

To reproduce the figures, serve a copy of the graph under
`examples/petri-nets/graph-editor/` beside Kleis `static/` and
`std_template_lib/`. Open `/static/graph_editor.html?domain=petri`,
load `trap_entry`, select **Show component IDs**, then **Simulate →
Explore from start**. Follow `reserve → capture → preflight → publish →
fetch_ok`. Select `stack_fault` to inspect the quarantined image.
The screenshots use Kleis `6a94dff1`.

| Evidence | Recorded result |
| --- | --- |
| Kleis and Z3 | 15 obligations passed. All [nine false witnesses](../theories/trap_entry_false_witnesses.kleis) were disproved. |
| Differential checks | 18 phase/outcome checks including disabled sinks, 64 publication guard combinations and eight detected mutations. |
| Editor and independent token firing | 13 places, 15 transitions, 40 unit arcs. Ten reachable markings, 15 edges, no active deadlocks or cycles. |
| Reference code | All 70 Cranelift repository tests and ten selected Anka protected-event tests passed. |

**Proof boundary.** There are at most six stage advances if each stage
resolves. The model assumes a precise freeze, an atomic selector, faithful
cell copies, trusted validation inputs and all-or-nothing Fabric stores.
It checks the consequences of those rules. It cannot establish their
implementation in a pipeline, the completeness of a concrete frame layout,
DMA isolation or progress during stalls. The pending-bit law checks
coalescing, leaving arbitration and nesting open. A complete graph search
includes both failure exits.

**[SH04 handoff](Trap-return.md).** Specify ERET validation for the active kernel and the
saved caller independently. Bind the exact image and authorized results,
reject stale or substituted contexts before any restore, consume once and
preserve new pending events. Revisit the same-domain checks in
`protected_syscall_image`, `write_syscall_result` and `event_return` together.
Keep this candidate in `anka-cranelift` until implementation traces agree.

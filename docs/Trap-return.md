# SH04 · Safe ERET and privilege isolation

**Finding.** The current return path can consume the saved event before it
knows whether the caller can fetch the next instruction. In a CPU test we
revoked the caller's code while the handler was running. ERET returned to
user PC 4 and popped the frame. The next fetch raised `StaleGeneration`.
The CPU enforced revocation, but by then the original event was gone.

For the [SH03 trap entry](Trap-entry.md) design, we propose checking the
return destination while the protected image is still available. A failed
check leaves the event in quarantine. A successful return publishes the
whole caller state and consumes the event in one step.

This is a checked design for **one synchronous user syscall**. The guest
scheduler, two-process isolation and bridge retirement required by
[SH04](Anka64-self-hosting.md) remain open.

[MCPUR2.06](../mcpur2/eret.md) exercises this boundary on the standalone scalar machine, including a rejected continuation and a guest-computed return value.

## What the reference CPU does

The [three regression tests](../tests/trap_return.rs) execute encoded TRAP
and ERET instructions on Anka revision `b1c0b09`. The legacy constructor
uses separate caller and vector pages in the same process domain. The
harness can modify machine state between instructions.

| Experiment | Observed behavior |
| --- | --- |
| Revoke caller text during service | Return succeeds, then fetch faults as described above. |
| Alter the public return privilege | The CPU raises `ControlFlowViolation` before popping or changing PC or registers. Repairing the header in the harness allows return with the timer pending and interrupt enable restored. A second ERET at PC 4 fails. |
| Force user mode at the handler PC with the protected event intact | ERET accepts the frame and returns to user PC 4. This requires harness intervention. We have no evidence that a user program can create this state or elevate privilege. |

In Anka's `src/anka64/core.rs`, `event_return` (982–1013) checks the
protected stack against the public header, depth, context, domain, profile,
image and handler frames. It has no explicit supervisor check or Fabric
argument. `Sem::Eret` (1449–1470) maps rejection to a control-flow fault.
The host path in `os.rs` also uses this primitive.

A domain switch on entry alone would break the current equality check
between the saved and active domains. Update `protected_syscall_image`,
`native_syscall_identity`, result writers and `event_return` together.
The syscall helpers already check supervisor authority. Preserve that
check and bind the active kernel and saved caller separately. Sealing a
typed result with `result_consumed` and popping a return event are distinct
operations. Existing typed helpers need separate policies before migration.

## Proposed return sequence

The [Kleis theory](../theories/trap_return.kleis) imports SH03. Both permit
and denial paths use the same checks. K denotes the authorized supervisor
domain and U the saved user domain.

1. **Freeze** normal execution. Pin the protected image, event and result
   set. Keep newly arriving interrupts pending.
2. **Authenticate** the active supervisor in K and the saved target in U.
   Require distinct domains, matching context and nonzero event ID, an
   intact top frame of the expected cause and origin, and no outstanding
   handler frames.
3. **Validate** both domain incarnations, the exact saved PC, alignment,
   permission to fetch all four bytes and a live caller stack. Reusing a
   numeric domain ID cannot revive an old binding.
4. **Stage** the saved state privately. Only service-approved scalar lanes
   R0–R12 may override saved words. A write to either half of a pointer
   pair clears its tag even if the bits happen to match. Preserve FP, LR,
   SP and untouched lanes. Restoring a tag grants no lifetime extension.
5. **Publish** only if all guards still hold, the image is present, the
   snapshot version is unchanged and execution is quiescent. Atomically
   release U, consume the event, restore the interrupt mask and preserve
   pending events. Continue to check ordinary fetches after publication.

Failure at any check disables normal issue, discards staging and withdraws
the handler's active authority. The protected image stays frozen for
containment. The model provides no retry from quarantine. Recovery policy
must be specified separately.

## Explore both outcomes

[![Kleis Graph Editor showing the SH04 return net and reachability results](images/trap-return.png)](images/trap-return.png)

Open the [saved net](../theories/graph-editor/trap_return.kleis), enable
**Show component IDs** and choose **Simulate → Explore from start**.
The explorer enumerated **8 markings and 11 edges**, including two
observation edges, with one terminal, zero deadlocks and no cycles.
The red token shows the live simulation. Browsing search results leaves
that simulation in place.

Follow `freeze → authenticate → validate → stage` to S6. The image, bank
and staging area are all present. Compare the two choices from there.

| Publish at S6 | Change after staging at S6 |
| --- | --- |
| [![S7 with only resumed marked](images/trap-return-success.png)](images/trap-return-success.png) | [![S3 with quarantine and image marked](images/trap-return-quarantine.png)](images/trap-return-quarantine.png) |
| `publish` reaches S7. Only `resumed` remains. | `changed` reaches S3. Only `quarantine` and `image` remain. |

All four failures reach S3, so the explorer displays the shortest route
via `bad_frame` even when you chose `changed`. S5 is a common observation
sink. Its incoming edges record the outcome for the editor. They do not
execute on the CPU or authorize disposal of a quarantined image.

## Reproduce and interpret the evidence

From the repository root with Kleis and the sibling Anka checkout available, run

```sh
python3 -B scripts/check-trap-return.py
cargo test --locked
(cd ../anka && cargo test --locked --lib p107_event_)
```

The [checker](../scripts/check-trap-return.py) verified 19 obligations,
disproved [10 false claims](../theories/trap_return_false_witnesses.kleis)
and caught 12 deliberately weakened rules. It compared 14 phase cases,
64 final guard combinations and 128 scalar lane cases. The final obligations
connect phase advance to consumption, exclude retry and check the SH03
save/restore round trip for an arbitrary untouched word.

The [shared net checker](../scripts/check_entry_net.py) compares every
reachable marking and labeled successor with the expected resource sets.
Removing the arc from `bank` to `changed` in a temporary copy left a bank
token in quarantine and the checker rejected it. The CPU suite passed all
73 repository tests and 10 filtered Anka protected-event tests.

**Limits.** A completed sequence takes at most five machine transitions.
This bound assumes checks finish. The model assumes trustworthy permission
evidence, immutable protected storage and snapshot versions that cannot
cycle back to an old value while referenced. The net abstracts those
checks into choices. Neither result proves progress of the underlying
hardware, correctness of actual service outputs or freedom from kernel
crashes. Interrupt nesting, migration and concurrent revocation still
need implementation tests.

Before promoting the theory to Anka, trace a real K-to-U return, inject
revocation at each boundary and compare the resulting state with the
model. Include a pending interrupt at publication and a second process
attempting to use the first process's event.

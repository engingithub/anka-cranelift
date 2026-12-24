# K4L.3b · Machine resource interface

This experimental scalar board models the hardware beneath the
[hosted reference](K4L.3a-hosted.md). It has no process table, scheduler,
SPAWN or WAIT implementation. The boot input is one supervisor ROM and
four positive capacities (objects, domains, mappings and contexts).
Each table supports up to 4096 entries. The hardware issues distinct
nonzero 64-bit incarnation IDs from one non-wrapping sequence for the
duration of a boot. An ID includes generation by construction. Slots
can be reused without reusing an ID. Only supervisor execution can
address the command port. Root ID 1 is fixed for this single-root board.

## Port

The supervisor starts at ROM offset zero (QEMU address 0x4000).
Use aligned 64-bit words at 0x5000. Arguments remain until overwritten.

| Index | Meaning |
|---|---|
| 0 | Command doorbell |
| 1–3 | Root, domain ID, object ID |
| 4–7 | Offset, length, virtual address, permissions (R=1, RW=3, RX=5) |
| 8–10 | Context ID, saved event or pending read ID, timer quantum (zero disables) |
| 11 | Result, zero on denial, one on success or a fresh ID |
| 12–15 | Last event cause (1 timer, 2 TRAP, 3 fault), event ID, context ID, captured scalar R1 |
| 16 | Completed read value |
| 17–20 | Object, domain, mapping and context limits |
| 21–511 | Supervisor scratch |

Words 11–20 are read-only. Guest user addresses resolve only via the
active domain. Each access must fit a single map with sufficient rights.
The scalar window is 128 KiB. This board allocates separate physical
banks of up to 4096 bytes each. Guests cannot request physical aliases.

| Op | Effect |
|---|---|
| 1 | Allocate a fresh domain. |
| 2 | Allocate a sealed RX object from a checked ROM slice or a zeroed RW object (offset zero). |
| 3 | Derive and install a nonempty map in an unstaged domain. Check containment, disjoint virtual spans and attenuation. |
| 4 | Stage one private context in the domain. Word 6 supplies aligned executable PC, word 4 supplies aligned SP with a writable word below it. |
| 5 | Publish once. |
| 6 | Dispatch once with the requested quantum. |
| 7 | Select an exact parked context and event for restore. The next instruction must be ERET. Faulted contexts cannot resume. |
| 8 | Retire a parked context and its domain and maps using the saved event ID. |
| 9 | Abort an unpublished domain and its construction. |
| 10 | Release an unmapped, unpinned object and scrub its backing. |
| 11 | Begin an eight-byte read at word 6 in the parked domain, binding the outstanding work to the current event. |
| 12 | Complete the pending read once using its ID. |

A pending read prevents resume and retirement. HALT requires empty
tables. Return from a fault, editing a saved PC or injecting a register
image through the port is unsupported. These are hardware checks.
Guest code decides whether to retry, abort, retire or dispatch another
context. The general protected frame and pointer machinery still needs
integration with this scalar profile.

## Verification

Both boards executed the identical [supervisor programs](evidence/k4l3b/)
built by the [diagnostic assembler](../scripts/k4l3b_rom.py).
The supervisor reads each capacity back and checks every command outcome.
Unexpected results execute an invalid instruction. The two suites check
the event tuples (cause, event, context, R1) and total steps independently.
A denied fetch consumes a step, so the step total can exceed committed
instructions. A successful HALT requires zero live domains and objects,
which also excludes associated maps and contexts.

| Program | Objects / domains / maps / contexts | Steps | Observed behavior |
| --- | --- | ---: | --- |
| small | 3 / 2 / 4 / 1 | 238 | Fill all four tables, reject excess requests, abort private construction and release every object |
| large | 5 / 4 / 8 / 3 | 410 | Repeat above the smaller capacity with three coexisting staged contexts |
| switch | 4 / 2 / 4 / 2 | 523 | Preempt A, run B, settle A's read, restore both through ERET, retire both |
| maps | 2 / 1 / 5 / 1 | 461 | Reject invalid rights, bad geometry, stale IDs, fetch past an executable end and a load spanning adjacent maps |

The two-context test maps different code at virtual 0x2000 and private
stacks at 0x6000. A stores 11 at SP−8. The timer fires after the store.
B reads zero from its own SP−8 and traps. The supervisor can complete
A's pending read only with the right context and read identity. The
result is 11. A resumes, reloads 11 and traps. B resumes and attempts to
write to 0x5000. An unmapped user address faults even though the same
address is the supervisor port in privileged mode. The two-stage
selection and ERET prevent a guest-supplied return PC.

| Cause | Event ID | Context | R1 |
| --- | ---: | ---: | ---: |
| A timer | 10 | 5 | 11 |
| B trap | 12 | 9 | 0 |
| A trap | 13 | 5 | 11 |
| B fault | 14 | 9 | 0 |

The [MCPUR2 implementation](../mcpur2/src/boot/entry/resources.rs)
uses Fabric issue, prepare and finish for instruction fetch and data
access. A pending read holds the DMA port. In QEMU the standalone TCG
helper resolves the instruction at execution time. This avoids retaining
A's instruction when B executes at the same PC. The CPU translation
window supplies backing for TCG lookup only. The independent C model
pins a read until the matching completion.

Run from anka-cranelift with the sibling anka-qemu tree available.

```sh
python3 -B scripts/k4l3b_rom.py
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --test k4l3b
python3 -Bu mcpur2/check-cpu.py
bash ../anka-qemu/qemu/standalone.sh
```

The [Rust tests](../mcpur2/tests/k4l3b.rs) and QEMU checker also reject
eight bad capacity profiles, ten writes to immutable port words, ERET
without selection and HALT with a live domain. The CPU checker removes
13 individual guards in temporary builds. All 13 changes failed tests.

## Limits and handoff

This is a scalar hardware result. Objects come from checked ROM slices
or zero-filled banks. One active CPU time-shares resident scalar
contexts. There is one context per domain and one trusted supervisor.
The profile supports MOVI, comparisons, aligned 64-bit LD/ST, user TRAP
and supervisor branches, ERET and HALT. The timer is a per-dispatch
instruction countdown. The read operation exercises outstanding custody
without a complete DMA device. Map rights come from the root. Arbitrary
cross-domain delegation and revocation remain separate work.

K4P already tests protected frame, pointer and return authority on
pre-admitted banks. This new resource path does not yet save those
protected banks. It also lacks the general loader, protected callable
entry and guest kernel services needed for K4L.1 replay. No K4L.3
native acceptance level is claimed.

For [K4L.3c](K4L.3-process-memory.md#revised-implementation-sequence),
keep the process table, descriptor validation, entry selection, WAIT
policy and scheduling in the existing Anka OS. Reconcile its stack
sizes and protected context requirements with this board before running
the real kernel. The 4 KiB object size and opcode subset bound this
experiment only. Preserve the [K4L.3a](K4L.3a-hosted.md) reference when
compiling and comparing the port.

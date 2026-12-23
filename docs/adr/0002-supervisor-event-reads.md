# ADR 0002 · Read-only scalar event registers

**Status** Experimental for MCPUR2.08. This decision concerns MCPUR-2's
single synchronous scalar event profile. It does not allocate an ISA
opcode or standardize addresses for Anka, QEMU or FPGA hardware.

## Problem

[TRAP entry](../../mcpur2/trap.md) installs a clean supervisor register
bank. The handler needs a request number and one authorized argument.
Inheriting user registers would expose unrelated caller state. Mapping
the complete event frame would expose return authority and bind guest
code to its layout. Host-side dispatch would defeat the guest policy
experiment.

## Decision

Use two exact, read-only, 64-bit register addresses decoded by ordinary
LD in supervisor service. Reuse the protected event checks from ERET
without consuming the frame or granting access to caller memory.

| Address | Value | Additional constraint |
| --- | --- | --- |
| 0x9020 | Saved TRAP immediate | Current synchronous event |
| 0x9028 | Saved R0 bits | TRAP matches the binding staged at [launch](0001-first-user-entry.md) |

Both reads require a live and authenticated top frame, the matching
context, event and bank, and a masked handler. Validate before changing
the destination or PC. Reject unauthorized access and quarantine the event.
The handler can examine an unknown request number without acquiring its
arguments. A permitted scalar read never confers pointer authority.

The launch binding limits argument access and result export. Guest code
compares the argument, chooses whether to perform the operation and
writes the result. A normal denial uses the same validated ERET as a
success. An invalid frame cannot become a guest denial or host fallback.

## Consequences and review criteria

The [two-image experiment](../../mcpur2/guest-policy.md) changes only the
guest comparison. The [tests](../../mcpur2/tests/policy.rs) exercise
unbound requests, bad addresses, missing handlers and caller restoration.
The service decoder is the only route to these registers. It models no
general peripheral bus or direct DMA access.

Future asynchronous events must have a distinct cause, no implicit
syscall argument access and no scalar export. Before expanding this
interface, specify per-service lanes, typed arguments, nesting and
ownership across context switches. Evaluate dedicated privileged
instructions if precise faults, ordering or requester isolation cannot
be enforced consistently by the board decoder.

# ADR 0004 · Bind a process switch to its memory authority

Accepted for the MCPUR2.10 fixed-placement board.

## Problem

Two programs can have identical entry PCs, stack pointers and generation
numbers. A valid address alone cannot tell ERET which process owns a
saved frame. The shared-map timer demonstration also cannot detect a
switch that restores registers while retaining the previous stack.

## Decision

Assign each process a fresh context identity at launch. Bind its sealed
text and writable stack to that identity and fixed physical windows.
Keep an independent protected copy of the suspended state. A slot number
selects an expected owner inside the board. Guest addresses cannot select
a bank.

The guest handler requests an exchange. [ERET](../../mcpur2/src/boot/entry/eret.rs)
checks the current event and both bindings, compares the incoming state
with the protected copy and preflights instruction fetch and the next
stack write. Recheck before publication. Publish the CPU, interrupt mask,
context, text and stack together under exclusive machine access. Retain
the outgoing state as the next protected copy. A failed check prevents
return to user execution. Check the active binding again before fetch.

## Consequences

[ADR 0003](0003-interrupt-delivery.md) still governs delivery. The guest
chooses when to switch. ROM1 retains its shared map. ROM2 requires the
second image and the guest's second entry setting.

This costs a duplicate saved context and assumes one serialized CPU,
two fixed allocations and generation 1. A change of generation invalidates
the binding. Dynamic replacement would require an authorized update of
the protected mapping. A parallel implementation would also need to
preserve the validation and publication boundary against concurrent
revocation. See the [two-process experiment](../../mcpur2/processes.md).

# ADR 0001 · First user entry through a one-shot supervisor device

**Status** Experimental decision for MCPUR2.07. Adoption by Anka, QEMU
and FPGA implementations requires a separate architecture review.

## Problem

A cold boot has no suspended caller. ERET requires an authenticated,
live event and an exact continuation. Manufacturing a return frame for
boot would couple process creation to the anti-replay rules of SH04.
A host launcher would also choose the first user state outside the guest,
making the [boot acceptance test](../Self-hosting-methodology.md#first-acceptance-test)
unable to distinguish a running kernel from fixture setup.

## Decision

Expose a single launch device to the reset supervisor. Use ordinary
64-bit ST instructions so the same assembler and linker can build the
guest today. A dedicated privileged instruction remains an alternative
if the board experiment demonstrates a stable interface. It would
require an opcode, decoder and toolchain agreement.

| Address | Meaning | Acceptance rule |
| --- | --- | --- |
| 0x9000 | Initial descending user SP | One write, aligned to eight bytes, 0x1008 through 0x2000 |
| 0x9008 | TRAP eligible for R0 export | One write, unsigned eight-bit value |
| 0x9010 | User entry byte offset and commit | Both settings present, aligned PC and complete executable word |

The first two writes may occur in either order. The final write checks
fetch and stack write authority with Fabric before exposing the user
bank. The new bank has a zeroed private stack, clear flags, zero scratch
registers, the staged SP, interrupts enabled and no event. The device
disappears on commit. A later supervisor handling a TRAP cannot reopen it.
R0 export permits a result to cross ERET. Guest code decides whether to
perform the requested operation.

Unknown addresses, duplicate settings, a premature commit or invalid
bindings stop reset without publishing user state. The ROM reader checks
geometry and seals code. It trusts firmware provenance. The host provides
neither initial PC nor SP through a process API.

## Consequences and review criteria

The [device implementation](../../mcpur2/src/boot/entry/rom.rs) assumes
one core, exclusive issue, immutable mappings and a fresh cold boot.
The three stores are device transactions decoded by the reset supervisor.
The private RAM banks use Fabric. No general MMIO bus or DMA route to the
device exists. Before hardware adoption specify bus ordering, privilege
and requester checks, reset during staging, stale writes across reset
incarnations, and arbitration with other cores. Keep general scheduling
and repeated context creation outside this one-shot mechanism.

The [ROM tests](../../mcpur2/tests/rom.rs) change only the guest entry
immediate, change SP, stop before commit, and attempt a user write.
The [linked trace](../../mcpur2/evidence/boot.txt) records the three stores
and first fetch. Revisit this decision if another implementation needs
a host-selected user context or a synthetic return event.

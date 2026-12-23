# ADR 0009 · Guest scheduling with a reusable child slot

Accepted for MCPUR2.15 development boots.

## Why change the board?

ROM2 starts with two contexts installed by the board. It can demonstrate
a safe switch, but a preinstalled peer cannot demonstrate process creation,
wait or slot reuse. [ADR 0008](0008-guest-fabric.md) delegates init's banks.
This profile adds an initially empty child slot. The guest kernel selects
a child entry, schedules it, records status and decides when to reclaim it.

## Development contract

ROM3 table version 3 requires an explicit `--schedule-board`, device mask
63, reset PC 172, vector 0 and init PC 4. The 72-byte user payload splits
into 56 bytes of protected init and a separate 16-byte child template.
The board reserves 0xc000–0xdfff for child text and 0xe000–0xffff for its
stack, including inactive placement pages. The existing kernel data bank
at 0xa000 stays separate. No child context exists at reset.

After authenticated event entry, LD at 0x9030 identifies the caller's
slot. ST at 0x9060 carries `(child_generation << 8) | op`. Generation 1
is the first allocation. Slot identity comes from protected state.

| op | Caller | Hardware action |
| --- | --- | --- |
| 1 or 3 | init syscall | Allocate a fresh context, private sealed text and clean stack. Start at child PC 0 or 4 respectively when dispatched. |
| 2 | init syscall or timer | Request dispatch of the runnable child. |
| 5 | child exit or illegal instruction | Request that ERET stop the child and resume init. |
| 4 | init syscall | Reap a stopped child. Check both banks and generation headroom before committing either release. |

The [guest vector](../../examples/link_boot.rs) keeps the shifted generation,
one queued dispatch and wait status at 0xa010, 0xa018 and 0xa020.
A queue entry includes its generation. A stale command fails closed.
Hardware preserves the high water mark of each bank's CPU and DMA tickets
through release, so an old completion cannot settle a new operation.

## Fault and return boundaries

The scalar child can load a constant into R0 and issue TRAP 7. Executing
ERET in user mode raises synchronous cause 258 with the faulting PC saved.
The handler assigns status 2. Normal exit status comes from the protected
scalar request. Init uses TRAP 7 to wait after the child has stopped.

The [ERET guard](../../mcpur2/src/boot/entry/eret.rs) validates both contexts
before publication, including the parked init grant. A failed check retains
the event and both contexts in quarantine. Successful publication swaps
the banks and marks the outgoing child stopped. Its saved image cannot
be dispatched again. Reaping is a later guest operation.

## Limits

This profile covers one parent, one outstanding child, a single queued
entry and a single CPU. The timer preempts init. A child runs to exit or
illegal instruction. There is no general blocking wait, arbitrary executable
loader, fairness guarantee or recovery from broken supervisor resources.
A pinned bank blocks release. Invalid commands quarantine the machine
instead of providing a retryable guest error ABI. Installed boot, live
relocation and a compiled Rust kernel remain separate milestones.

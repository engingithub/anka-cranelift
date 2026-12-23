# ADR 0003 · Interrupt delivery and shared-map context exchange

**Status** Experimental for MCPUR2.09. The linked guest controls the
timer and requests a switch. Hardware owns the pending bits, arbitration,
protected context storage and the final decision to publish.

## Decision

Follow [MCPUR's pending-source rules](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/core.rs#L1019-L1095).
One bit per source coalesces repeated posts. A tie initially selects
the timer and flips priority only after a successful tied delivery.
Leave the other bit intact. Keep this state outside the saved context.
Acknowledge the selected bit only after the handler bank is published.
A fault after publication leaves an accepted event in containment.

The ROM loop samples before each instruction fetch. A delivered interrupt
saves the interrupted PC. TRAP saves the checked successor. Both use the
same protected slot and entry checks. A typed cause prevents an interrupt
from acquiring TRAP argument access or scalar result export. The earlier
[scalar interface](0002-supervisor-event-reads.md) gains two cause values
outside the eight-bit TRAP range.

Use a one-shot instruction countdown for reproducibility. A tick follows
each successfully executed instruction after arming, including masked
service instructions. The arming store itself does not count. Expiry
posts the timer bit. A later post during the handler is a new pending
request. There is no wall-clock dependency or automatic periodic reload.

## Guest and hardware boundary

| Address | Phase | Contract |
| --- | --- | --- |
| 0x9018 | Reset ST | Optionally stage a second aligned entry in the same user text before launch. |
| 0x9020 | Service LD | Read TRAP 0–255, timer 256 or device 257. |
| 0x9030 | Timer service LD | Read the current slot, 0 or 1. |
| 0x9030 | Timer service ST | Write 1 once to request exchange with the other slot at ERET. |
| 0x9038 | Reset or timer service ST | Arm a nonzero countdown when disarmed. |

The board assigns unique context identities. The initial secondary
registers and flags are clear and SP is 0x1800. With two slots the primary
uses the upper half of the shared stack object and the secondary the lower
half. Validate the outgoing continuation and incoming entry, including
their respective stack ranges, before committing either. An invalid
exchange quarantines the event. Context selection stays with the guest.
A host round-robin callback would make the handler unnecessary. Immediate
exchange at the ST would expose the new context before return validation.

## Limits

These are local board addresses. Fixed stack ranges constrain return SP
but do not provide process isolation. The model has a single core, no
nested handlers and two shared-map slots. It preserves pending truth,
not a count of ticks. A counted clock, hardware bus ordering, multi-core
arbitration and independent process maps require separate validation.
See the [implementation evidence](../../mcpur2/timer.md).

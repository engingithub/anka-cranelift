# ADR 0006 · Scalar calls across boot and trap boundaries

Accepted for MCPUR2.12 with fixed code banks.

## Decision

Use one [ordinary instruction implementation](../../mcpur2/src/boot/entry/common.rs)
for reset, user code and supervisor service. Keep vector entry, MMIO,
TRAP, ERET and launch in their respective mode decoders. Preserve the
original straight-line smoke CPU as a separate profile.

Anka's reference core maintains a protected return stack in addition to
R14. A compiler spills R14 to ordinary writable memory during nested
calls. A reload from that memory cannot itself authorize a return.

- CALL validates the destination and continuation against the executing
  sealed bank before writing R14 and pushing the continuation and generation.
  The provisional board permits 64 outstanding calls per CPU context.
  Exhaustion faults before either write. This limit is independent of
  stack bytes and is a board choice, not an ISA constant.
- RET checks the top entry, R14, generation and executable destination
  before popping. A failed RET preserves the evidence. A taken branch
  also preflights the target. This is stricter than waiting for the next
  fetch in the reference scalar branch path.
- The protected stack follows the CPU through event capture and process
  exchange. A handler starts with an empty stack. Launch and ERET reject
  outstanding supervisor calls. User calls may remain suspended.
- The fixed bank association supplies code identity. The sole user stack
  and each ROM2 private stack use the full user window. ROM1 timer slots
  can access only their respective halves. Kernel stack access uses a
  separate Fabric bank. Aligned eight-byte accesses require a complete
  in-range word and checked address arithmetic.

## Boundary

MCPUR2.12 validates scalar control flow inside one fixed executable per
context. It cannot authorize dynamic rebinding using a generation number
alone. Before replacing an executable, bind return records to explicit
object identity or invalidate the entire context. Tagged pointers,
protected frame descriptors and function-entry validation require the
later Fabric and compiler work. The 64-call budget needs measurement on
larger workloads. See the [compiled experiment](../../mcpur2/nested.md).

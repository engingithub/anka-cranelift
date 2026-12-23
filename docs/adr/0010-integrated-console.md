# ADR 0010 · Call a compiled Rust quota policy from the guest

Accepted for the MCPUR2.16 development board.

## Authority boundary

[ADR 0009](0009-guest-scheduling.md) makes scheduling a guest decision.
Console I/O needs the same division of responsibility. Hardware can
authenticate a caller and determine which bytes it owns. Anka's OS
decides how much output to permit. Keep that decision in the original
Rust source so differential tests can detect a change in either compiler
lowering or emulator behavior.

Use ROM3 table version 4 with device mask 127 and a separate
`--kernel-board` selection. Retain the version 3 memory map. The linked
image has a 176-byte header, 724 bytes of supervisor code, 156 bytes of
protected init and a 16-byte scalar child template. Vector PC is 0, reset
PC is 328 and init PC is 4. Init closes its frame at 148 and halts at 152.
The fixed manifest remains a development constraint.

## Console request

Init executes TRAP 7 with scalar request 8 in R0, byte count in R6 and
a tagged pointer in R8:R9. The event port exposes the following reads to
authenticated supervisor service for the init slot on this trap.

| Address | Meaning |
| --- | --- |
| 0x9068 | Frozen scalar count. A tagged count is invalid. |
| 0x9070 | Number of consecutively initialized bytes from the verified data pointer to the first gap or end of the 16-byte local. |
| 0x9080 + 8 × i | One byte through a checked Fabric read. The index must be below both the count and initialized prefix. |

The [frame decoder](../../mcpur2/src/boot/entry/protected.rs) verifies
owner, generation, hidden pair kind, both register words and local bounds.
A forged pointer or invalid event fails closed. No caller can supply a
physical address. Zeroing a new stack establishes clean backing only.
PFRAME clears initialization bits for the output local. Each PWRITE
establishes the bytes actually written during this frame lifetime.

The [guest handler](../../examples/link_boot/output.rs) calls the linked
Rust leaf with used bytes from 0xa028 and the requested count. It compares
the whole request with the readable prefix before polling UART ready or
writing a byte. Policy or length denial returns all ones in R0. Success
updates accounting and returns the byte count. The host consumes UART
bytes and observes the trace. A stalled sink may keep the guest polling.
There is no atomic rollback of output after a device failure.

## Compiler boundary

The [frontend check](../../scripts/check-output-clif.py) extracts the
original constants and function body and changes the exported signature
to a no_std C ABI entry. It checks rustc's revision and captures optimized
CLIF from rustc_codegen_cranelift. The build uses an x86_64 frontend
configuration with 64-bit usize. Only the admitted scalar IR is portable
to this experiment. The host calling convention and native code never
enter the guest linker.

The experimental emitter maps scalar inputs to R0 and R1 and uses R2
through R5 as scratch. Anka64 returns a zero-extended boolean in R0.
The scalar AOM v6 interface uses integer lanes. The emitter discards
the IR entry nop and falls through adjacent blocks. Guest ankald resolves
a CALL_PC22 import. The [separate interop test](../../mcpur2/integrated.md)
also admits one fixed i32 forwarding call to a C function.

This is an external CLIF consumer with a small instruction subset.
A general rustc Anka target, protected pointer lowering from Rust, frame
metadata admission and arbitrary Rust-to-C signatures remain open.

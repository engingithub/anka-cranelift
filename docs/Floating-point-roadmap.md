# Anka64 floating-point roadmap

Rust and AnkaCC share one software floating-point baseline. Anka owns the
architecture contract. Keep this plan identical in both repositories.
It connects AnkaCC CCG-10 to RS03.1 in the native Rust compiler roadmap.

The first goal is to compile unmodified Rust libraries and ultimately run
rustc on Anka64. Advance FP01 through FP05 alongside RS03.1 as guest builds
expose dependencies. Keep an unresolved operation visible as a build error
until its implementation can be tested.

## Milestones and acceptance criteria

| ID | Work | Evidence required |
| --- | --- | --- |
| FP01 | [Shared soft-float ABI](FP01-soft-float-abi.md) specified. | Publish register layouts, format and rounding rules, boundary cases and common test vectors. |
| FP02 | Lower bit operations, classification and comparisons. | Test raw bit round trips, abs, negation, copysign, signed zeros, subnormals and unordered NaN comparisons. |
| FP03 | [Runtime imports and C calling convention](FP03-runtime-imports.md). | Match typed definitions to direct calls across objects, including wide values. Reject incompatible signatures and unresolved imports. |
| FP04 | Compile software arithmetic helpers. | Reuse the pinned Rust compiler_builtins implementations where available. Audit dependencies for recursion and run linked add, subtract, multiply and divide tests against independent expected bits. |
| FP05 | Complete conversions. | Check all supported integer and float widths in both directions and between formats, including halfway cases, overflow and language-specific behavior. |
| FP06 | Verify Rust and AnkaCC interoperability. | Link and execute calls in both directions. Check mixed arguments, live values across calls, protected pointers and exact return bits. |
| FP07 | Verify the baseline across machines. | Run the same linked AOM fixtures on Anka64Core, standalone QEMU and MCPUR2. Record image hashes, results and any instruction gaps. |
| FP08 | Evaluate optional FPGA acceleration. | Compare area, timing and workload performance with software. Require bit-level conformance, explicit feature selection and a working software fallback. |

## Implementation status

RS03.1 has tested Rust transport for binary16, binary32, binary64 and
binary128 and integer-to-float conversions on Anka64Core. FP02 covers
bit operations, classification and comparisons. FP03 emits typed runtime
imports and exercises the direct C ABI in each compiler. Mixed-producer
execution, general arithmetic and replay on all three machines remain open.

The baseline uses integer registers and integer instructions. It requires
no host floating-point service, Arm coprocessor or FPGA floating-point IP.
Future accelerators must preserve the calling convention. Keep baseline
images runnable on every implementation and gate any new instructions
on explicit target support.

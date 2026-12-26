# FP04 · Native software arithmetic

Run `python3 -Bu scripts/check-rs03.py` with the FP03 stage1 compiler.
The output directory `target/rs03/fp04/` contains the binary arithmetic
providers and the expected bits for all operations in `vectors.txt`.
The four fused multiply-add providers are in `target/rs03/fused/`.
To link a subtraction, include the addition provider for
the same format. All other providers stand alone. Keep the FP03 test
doubles in `fp03_defs/` out of arithmetic links.

## Sources and compilation

[build.py](../compiler/fp04/build.py) checks the SHA-256 of the pinned
compiler-builtins add, subtract, multiply and divide sources. It stages
15 definitions in temporary crates and compiles them with the patched
rustc and the existing Wasmtime Anka64 backend. The pinned checkout
stays unchanged. A source update requires reviewing the specializations.

* Each generic arithmetic body becomes a concrete C ABI definition.
  Explicit casts and plain assignments avoid generic calls and mutable
  reference temporaries. The subtraction wrappers flip the second sign
  bit and call addition through the typed C ABI.
* Division uses the upstream iteration schedule and reciprocal precision
  evaluated at compile time. The generator inlines the upstream Newton
  step and uses counted loops. Binary128 uses the half-width path, checked
  by a compile-time assertion.
* [wide_product!](../compiler/fp04/widen.rs) forms a full 256-bit product
  from integer partial products for binary128 multiply and divide.
  This avoids passing a u256 aggregate through the ABI.
* Arithmetic NaNs use the [FP01 canonical encoding](FP01-soft-float-abi.md).
  Bit transport still preserves payloads.
* [__divhf3](../compiler/fp04/div16.rs) supplies the missing binary16
  division. It normalizes finite operands, scales the denominator for
  subnormal results, and uses one unsigned division. The exact remainder
  decides rounding to nearest, ties to even. This avoids double rounding.

The backend implements parallel branch moves independently of the C
argument registers. A scratch register breaks cycles. It reads the low
limb for wide shift counts. In functions without stack slots it recycles
private scalar storage after a block's outgoing moves, retaining live
aliases, parameters and protected references. The 255-local frame limit
is unchanged.

## Fused multiply-add

The Anka64 intrinsic hook in [check-rs02.py](../scripts/check-rs02.py)
records three input lanes of the original type and one result of that
type. Both explicit FMA and Rust's permitted fused multiply-add go
through the typed [FP03 C ABI](FP03-runtime-imports.md). The import is
`fmaf16`, `fmaf`, `fma` or `fmaf128` for binary16 through binary128.
A binary128 triple uses R0 through R5.

[fused.rs](../compiler/fp04/fused.rs) implements the four definitions
using integers. It keeps the complete product in two words, aligns the
smaller operand with a sticky bit, adds or subtracts, normalizes after
cancellation and rounds once. The intermediate widths are 128 bits for
binary16 through binary64 and 256 bits for binary128. The build uses
release arithmetic so limb subtraction wraps when propagating a borrow.
The cases include `(1 + ulp) * (1 - ulp) - 1`, which must retain the
negative square of the ulp even though separate operations give zero.

## Evidence and scope

[link.rs](../compiler/fp04/link.rs) parses the provider objects, checks
their entire import graph and links the FP03 Rust arithmetic callers
through guest ankald. Only subtraction may have a relocation, exactly
one to its matching addition. Anka64Core executes the linked code and
checks the result words and the return stack.

[vectors.py](../compiler/fp04/vectors.py) computes expected bits using
exact rational arithmetic and a single ties-to-even rounding step.
Each of the 16 binary providers gets 400 pairs covering zeros, subnormals,
infinities, NaNs, cancellation, overflow, halfway cases and seeded random
operands. An additional 65,536 calls to __divhf3 pair every numerator
encoding with a permutation of every denominator encoding. The sweep
covers both input domains individually, a subset of the 2^32 possible
pairs. Another 512 triples per format exercise FMA, for 73,984 calls
in total.

FP04 verifies explicitly linked arithmetic objects. Installing a runtime
into a guest sysroot and compiling the full generic compiler-builtins
crate remain separate work. FP05 covers conversions, FP06 mixed Rust and
AnkaCC execution, and FP07 arithmetic replay on standalone QEMU and MCPUR2.

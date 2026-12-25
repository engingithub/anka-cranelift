# FP04 · Native software arithmetic

Run `python3 -Bu scripts/check-rs03.py` with the FP03 stage1 compiler.
The output directory `target/rs03/fp04/` contains one native AOM per
[FP03 import](FP03-runtime-imports.md) and the expected bits in
`vectors.txt`. To link a subtraction, include the addition provider for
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

## Evidence and scope

[link.rs](../compiler/fp04/link.rs) parses the provider objects, checks
their entire import graph and links the FP03 Rust arithmetic callers
through guest ankald. Only subtraction may have a relocation, exactly
one to its matching addition. Anka64Core executes the linked code and
checks the result words and the return stack.

[vectors.py](../compiler/fp04/vectors.py) computes expected bits using
exact rational arithmetic and a single ties-to-even rounding step.
Each of 16 providers gets 400 pairs covering zeros, subnormals,
infinities, NaNs, cancellation, overflow, halfway cases and seeded random
operands. An additional 65,536 calls to __divhf3 pair every numerator
encoding with a permutation of every denominator encoding. This gives
71,936 calls in total. The sweep covers both input domains individually,
a subset of the 2^32 possible pairs.

FP04 verifies explicitly linked arithmetic objects. Installing a runtime
into a guest sysroot and compiling the full generic compiler-builtins
crate remain separate work. FP05 covers conversions, FP06 mixed Rust and
AnkaCC execution, and FP07 arithmetic replay on standalone QEMU and MCPUR2.

# FP05 · Scalar floating-point conversions on Anka64Core

The Rust backend supports 108 directed casts between the four IEEE
formats and Rust integer types. The counts include `isize` and `usize`
as distinct Rust types. Both have 64 bits on Anka64.

| Source | Destination | Casts | Default linked checks |
| --- | --- | ---: | ---: |
| Signed and unsigned 8, 16, 32, 64, 128 and pointer-sized integers | f16, f32, f64, f128 | 48 | 4,544 |
| f16, f32, f64, f128 | Same 12 integer types | 48 | 12,720 |
| f16, f32, f64, f128 | Each other float format | 12 | 3,180 |

## Compiler path

The [private cg_clif build](../scripts/check-rs02.py) keeps each Rust
cast in CLIF for the Anka64 target. FP05 uses `fpromote`, `fdemote`,
`fcvt_to_sint_sat` and `fcvt_to_uint_sat`. The existing
[integer conversion](../compiler/rs02/alu.rs) handles `fcvt_from_sint`
and `fcvt_from_uint`. These operations use baseline integer instructions.
They do not depend on the FP04 arithmetic providers or a hardware FPU.

The [emitter](../compiler/rs02/float.rs) unpacks the source sign and
exponent and aligns the significand across two registers, low limb first.
It normalizes nonzero subnormals with the existing 128-bit leading-zero
count and shift. It examines both limbs for binary128 NaNs.

* Rust safe float-to-integer casts truncate toward zero, clamp to the
  destination range and return zero for NaN. Signed 128-bit bounds
  and two-word negation include the carry or borrow across bit 64.
* Finite widening is exact. Narrowing rounds directly to the destination
  precision with ties to even. Subnormal results retain fewer bits.
  Carry can promote a subnormal to normal or overflow to infinity.
  Underflow preserves the sign of zero.
* Format changes yield the positive quiet NaN specified by
  [FP01](FP01-soft-float-abi.md). Transport and same-format copies
  preserve the original bits.

## Reproduction

Run the standard regression from the repository root.

```bash
python3 -Bu scripts/check-rs03.py
```

For all 65,536 binary16 encodings across all 15 destinations, run

```bash
ANKA_FP05_ALL_HALF=1 python3 -Bu scripts/check-rs03.py
```

The [generator](../compiler/rs031/fp05.py) emits ordinary Rust `as`
casts. It computes expected results independently using exact rational
arithmetic, integer saturation and ties-to-even rounding. Cases include
signed zeros, subnormal boundaries, NaNs, infinities, values next to
integer limits, midpoint neighbors and seeded random bits. The opposite
direction uses the pinned host rustc constant evaluator.

[Linked tests](../compiler/rs031/scalar_test.rs) check the emitted
instruction list and reject imports and relocations before linking each
cast through guest ankald. Anka64Core and Fabric execute the calls.
Checks include canonical return words and an empty return stack.
The standard run covers 20,444 conversions. The extended run replaces
the sampled half inputs and covers 996,090 float-source casts plus
4,544 integer-source casts.

Find the new rlib, AOM members and reference file under
`target/rs03/fp05/`. The integer-source fixture remains under
`target/rs03/numeric/`. The conversion evidence covers Rust on
Anka64Core. C requires a representable truncated integer for a defined
result. Rust saturation does not define C behavior outside that range.
FP06 covers mixed producers and FP07 covers replay on the other machines.

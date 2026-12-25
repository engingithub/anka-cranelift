# FP01 · Anka64 software floating-point ABI v1

**Status — specified, pending implementation.** Anka owns this contract.
The copy in anka-cranelift and the [vectors](FP01-vectors.json) must agree
byte for byte with Anka. See the [roadmap](Floating-point-roadmap.md)
for implementation and machine verification milestones.

## Boundary

Use the profile identifier `anka64-soft-float-v1` for fixed-prototype
direct calls between Rust `extern "C"`, AnkaCC and software helpers.
Require an exact match of profile, symbol, ordered logical parameter types
and result before admitting a cross-object call. Compare integer widths
and signedness, float formats and full protected pointer types. Only
normalize source aliases that denote the same ABI type. Use the declared
C link name, without Rust-internal signature prefixes.

The profile covers float scalars, ordinary fixed-width integers through
64 bits, protected data pointer arguments and a single numeric or void
result. Apply existing integer extension and pointer checks. Reject unsupported
signatures during compilation or linking. These include variadics, indirect
calls, by-value aggregates, implicit context arguments, integer pairs wider
than 64 bits and overflow into a packet. Existing non-FP call profiles
retain their rules. Wide integer conversion helpers need a separately
agreed signature or internal lowering.

## Payloads

Use IEEE binary interchange bits in little-endian memory, with no boxing.
Each format has one sign bit. The table gives exponent and stored fraction
widths. Sizes describe payload bytes only. Access memory through the normal
protected object and alignment checks. Register padding is never stored
into adjacent objects.

| Rust | AnkaCC mapping | Bytes | Exponent | Fraction | 64-bit scalar lanes |
| --- | --- | ---: | ---: | ---: | --- |
| f16 | explicit _Float16 extension | 2 | 5 | 10 | low 16 bits, upper 48 zero |
| f32 | float | 4 | 8 | 23 | low 32 bits, upper 32 zero |
| f64 | double | 8 | 11 | 52 | one complete word |
| f128 | explicit _Float128 extension | 16 | 15 | 112 | low word, then high word |

Require explicit frontend support for each extension. There is no implied
mapping for `long double`. A fixed `float` parameter retains binary32.
Callers and returning callees must zero unused bits. Consumers interpret
only the declared payload. Transport, spills and bitcasts preserve every
payload bit, including signaling NaNs and the sign of zero.

## Calls

Allocate R0 through R7 in declaration order starting at R0.

1. A narrow or single-word numeric argument consumes the next lane.
2. Binary128 consumes the next two consecutive lanes, even at an odd
   starting index. Both lanes are ordinary scalar data.
3. Round a protected pointer up to the next even lane and allocate the
   authenticated pair there. Skip any gap permanently. Keep its provenance,
   bounds, permissions and lifetime through calls and protected spills.
4. Reject the whole signature if any argument would extend past R7.
   Never split a value, reuse a gap or borrow a hidden register.

Return one word in R0 or binary128 in R0 (low) and R1 (high). Void has
no result. No hidden result pointer is used. Treat R0 through R12 as
volatile across calls. Preserve live values in appropriate scalar or
protected slots. Respect TC144's R8:R9 target and R10:R11 packet
reservations, R12 scratch and R13/R14/R15 frame, link and stack duties.
There is no separate floating register file or saved FP environment.

For example, `(f32, f128, data pointer, f16) -> f128` uses R0, R1:R2,
a hole at R3, R4:R5 and R6. The result overwrites R0:R1. Two scalar
words never confer the authority of a protected pair.

## Numerical behavior

* Round once to the destination format, nearest with ties to even.
  Preserve gradual underflow, signed zeros and infinities. Use IEEE
  default nontrapping results. There are no observable exception flags
  or dynamic rounding modes. Keep multiply and add separate unless the
  source explicitly requests a fused operation.
* For add, subtract, multiply, divide and float-format conversion yielding
  NaN, produce a positive quiet NaN with just the top fraction bit set.
  Helpers that propagate different payloads require normalization at the
  operation boundary. Never normalize an ordinary call argument or return.
* Negation toggles the sign bit, abs clears it and copysign replaces only
  that bit. Classify from the bits. For either NaN operand, equality and
  ordered comparisons are false and inequality is true. Signed zeros
  compare equal. Total ordering is a separate operation.
* Convert integers directly to the requested format, avoiding double
  rounding. Widen finite floats exactly. Narrow with the same rounding
  rule, including overflow to signed infinity where required.
* Float-to-integer casts truncate toward zero. Rust safe casts saturate
  out-of-range values and map NaN to zero. C requires a representable
  truncated integer for a defined result. Keep language-specific checks
  in the lowering or wrapper. Do not assume a common out-of-range result.

## Implementation gates

The existing Rust scalar path supplies the register model. Its private
AOM v6 scalar tags cannot distinguish f64 from u64 or describe a wide
result unambiguously. FP03 must carry and validate typed signature evidence
for imports and exports before enabling this profile. No new AOM tag is
allocated here. Reject absent evidence and mismatches, including a
single f128 versus two f64 parameters.

The pinned rustc foreign classifier currently makes values wider than
64 bits indirect. FP03 must reconcile both ends for f128, including the
return, and teach AnkaCC's one-lane scalar allocator the wide numeric
case. Until then reject such foreign calls. Keep pointer classification
independent. Check each helper's real prototype and dependency graph.
For example, `__addsf3` requires `(f32, f32) -> f32`. Its implementation
must not lower back into itself.

## Vector format

Register indices are decimal. `starts` lists the first register of each
argument and `returns` lists all result registers. `ptr` stands for an
already validated data pointer in placement tests only. Transport rows
contain the format, payload hex and register hex in register order.
Conversion rows contain the destination, exact decimal integer and expected
payload hex. Each hex string is written most significant digit first.

Run `python3 scripts/check-fp01.py` in Anka. With sibling checkouts,
add `--mirror ../anka-cranelift/docs` to compare the published files.
This checks the specification examples on the host. FP06 and FP07
require generated code and actual machine execution.

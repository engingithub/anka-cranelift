# FP03 · Anka64 floating runtime calls

The [FP01 profile](FP01-soft-float-abi.md) now has a register-only
implementation for direct C calls with a floating argument or result.
Rust and AnkaCC share logical AOM types and the protected call layout.
Keep this document identical in both repositories.

## Object contract

AOM v6 retains its symbol geometry. FP03 extends the accepted tag set.
The ordered parameter list and return tag are the signature evidence.
One binary128 parameter consumes one signature position and two ordinary
registers, low word first. Two binary64 parameters therefore have a
different signature. The public C name stays unchanged.

| AOM tag | Type | Transport |
| --- | --- | --- |
| 16, 17 | binary16, binary32 | One zero-extended word |
| 18 | binary64 | One word |
| 19 | binary128 | Two consecutive words, including R1:R2 |
| 6, 7 | signed, unsigned 8-bit integer | One extended word |
| 8, 9 | signed, unsigned 16-bit integer | One extended word |
| 20, 21 | signed, unsigned 32-bit integer | One extended word |
| 11, 12 | signed, unsigned 64-bit integer | AnkaCC long and unsigned long |
| 1007 | mutable unsigned byte pointer | Even protected pair, argument only |
| 3 | void | No result |

Tags 16 through 21 identify the new profile in function records. Older
tools can reject these records. Rebuild the compiler and guest linker
together. Scalar tag 1 carries too little type information for this
boundary. The ordinary private Rust convention retains its existing
symbols. Use AnkaCC long for Rust i64. The current AnkaCC integer model
does not supply a corresponding 32-bit C spelling for tags 20 and 21.
The initial protected pointer path forwards an existing mutable byte
pointer. Other pointee types and qualified pointer signatures need
additional evidence and lowering.

The pinned rustc classifier now passes a binary128 scalar directly in
both directions. Other wide integer values, aggregates and explicitly
indirect parameters keep their prior handling. The backend checks for a
direct, fixed prototype, rejects a register overflow and spills protected
pointers to dedicated pointer cells. Anka's argument snapshot preserves
both scalar words for a wide value. AnkaCC uses the same placement for
`_Float16`, `float`, `double` and `_Float128` in protected calls.
This covers transport. C floating constants, arithmetic and general
implicit conversions are outside this milestone.

## Generated imports

The staged Rust frontend records the source format and helper name
when creating a CLIF call. The backend binds the declaration by function
ID and checks argument and result layouts. Each helper takes two values
of the stated format and returns one value in that format.

| Format | Add | Subtract | Multiply | Divide |
| --- | --- | --- | --- | --- |
| binary16 | `__addhf3` | `__subhf3` | `__mulhf3` | `__divhf3` |
| binary32 | `__addsf3` | `__subsf3` | `__mulsf3` | `__divsf3` |
| binary64 | `__adddf3` | `__subdf3` | `__muldf3` | `__divdf3` |
| binary128 | `__addtf3` | `__subtf3` | `__multf3` | `__divtf3` |

The pinned compiler_builtins source includes 15 of these definitions.
FP04 needs a provider for `__divhf3`. Missing definitions fail linking.
No runtime library is installed by FP03. A direct self-import fails
code generation. FP04 also needs a transitive dependency check before
accepting real arithmetic implementations.

## Verification

In anka-cranelift, run `bash scripts/build-rustc-anka64.sh --host`,
`python3 -B scripts/check-rs01.py --foreign` and
`python3 -Bu scripts/check-rs03.py`. The Rust fixtures check all 16
generated imports and their relocations. Separate test-only C ABI
definitions return chosen operands to expose register mistakes.
Tests execute mixed calls through guest ankald and Anka64Core, and
require missing definitions, incorrect parameters, incorrect returns
and a split binary128 definition to fail linking.

In Anka, run `cargo test --lib fp03_`. The Stage-3 probe compiles
a nested C call and executes it on Anka64Core. It verifies preservation
of both words of a NaN payload across an odd starting register, a
protected local and a return. Layout tests cover pointer alignment,
the last register pair and rejection past R7. Run
`cargo test --lib fp03_producer_build -- --ignored` to have Stage-3
build and validate the ABI-2 compiler object.

These are separate Rust and C execution tests. FP06 still needs
direct calls between the two producers, including compatible protected
call metadata. FP07 covers standalone QEMU and MCPUR2 replay.

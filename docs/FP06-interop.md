# FP06 · Rust and AnkaCC on Anka64Core

Run `python3 -Bu scripts/check-rs03.py` in anka-cranelift. The
`link_rs031_fp06` test builds and executes mixed protected images with
the [FP01 ABI](FP01-soft-float-abi.md). The test uses the current sibling
Anka sources in an isolated probe. It does not install a compiler or
runtime in Anka.

## Producers and link

* The patched stage1 rustc compiles [13 C ABI functions](../compiler/fp06/fp06.rs)
  into an rlib with the existing Wasmtime backend. The build sets
  `ANKA_TC144=1` for that rustc invocation only.
* The [probe bridge](../compiler/fp06/bridge.rs) bootstraps CC_B and
  compiles Anka's `ankacc2_stage3.c`. This compiler runs under Anka
  supervision in protected application mode (profile 2) to produce
  seven AOMs from the C sources, including two negative controls.
* Guest ankald links the admitted objects. The harness supplies a
  protected entry that calls the first producer, waits for its return,
  and checks both the maximum nesting depth and an empty return stack.
  Anka64Core and Fabric execute the resulting code.

The [FP03 signature tags](FP03-runtime-imports.md) describe the logical
parameters and result. AnkaCC also emits TC144 call evidence. Once any
module supplies it, the linked program must cover every function and call
site. Combining the older Rust objects with Stage-3 output failed this
check even when the AOM signatures matched.

The [Rust emitter](../compiler/rs02/data.rs) now derives TC144 entry,
function and direct-call records from the final AOM symbols and CALL
relocations. It uses the same ANKATY1 type evidence in the call table
and the object interface. The same encoder prepares the harness entry
and the FP04 addition provider without changing their instructions.
Register-only calls clear R10:R11 after reloading arguments. The core
requires a null packet pair when no argument packet is present.

Use this opt-in mode for fixed-prototype FP01 C ABI functions with
direct register calls. It leaves the existing private Rust ABI unchanged.
It does not convert arbitrary Rust objects, static data, variadic calls
or indirect calls to the Stage-3 profile.

## Execution checks

The [linked test](../compiler/fp06/link.rs) runs 533 cases across 12 images.

| Cases | Path | Evidence |
| ---: | --- | --- |
| 64 | Rust to AnkaCC | Two selectable operands in each of binary16, binary32, binary64 and binary128, with an unsigned long selector. |
| 64 | AnkaCC to Rust | Same bit-exact checks in reverse, including signed zero, subnormal, largest finite, infinities and signaling and quiet NaN payloads. |
| 4 | Both directions | The caller swaps two binary128 values, passes one in R1:R2, then selects either the returned value or its saved original using a live flag. |
| 1 | AnkaCC to Rust to AnkaCC | A protected byte pointer skips R3, occupies R4:R5 and crosses both boundaries. The final C function writes 93 into the original local. The test checks the adjacent float lanes and returned binary128 bits. |
| 400 | Rust to AnkaCC to Rust to __addtf3 | The C function forwards both binary128 operands. Rust performs addition through the native FP04 helper. The expected bits come from the independent rational oracle. |

Two independently compiled, valid C modules must fail mixed linking.
One defines an argument as signed long where Rust expects unsigned long.
The other declares a Rust double function with float arguments and return.

## Outputs and limits

Under `target/rs03/fp06/`, the rlib and its AOM members are Rust output,
`ankacc/` contains the C objects, `runtime/` contains the TC144 addition
provider, and the twelve `.bin` files are linked images. The test supplies
input registers and stack mappings. These are harness images, not bootable
programs. The RS03 manifest includes SHA-256 hashes of the outputs.

FP06 establishes call interoperability on Anka64Core. The C code
transports floating values and uses integer control flow. The arithmetic
path uses Rust's compiler-generated import. General C floating-point
expression lowering remains outside this evidence. [FP07](FP07-parity.md)
replays these same twelve images on standalone QEMU and MCPUR2.

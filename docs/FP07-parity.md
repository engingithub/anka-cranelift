# FP07 floating-point execution parity

Anka64Core, standalone QEMU TCG and MCPUR2 agree on all 210 linked images.
The default run executes 230,770 cases and 118,084,886 guest instructions
on each machine. The original 188 images cover floating-point behavior and
integer NonZero controls. Another 18 images cover integer byte
swaps, enum arguments and floating-point status returns. Four more
images exercise fused multiply-add at all supported precisions.

| Suite | Images | Cases | Instructions per machine |
| --- | ---: | ---: | ---: |
| FP02 bits, classification and comparisons | 32 | 134,096 | 51,178,868 |
| FP03 typed imports with stand-in providers | 3 | 4 | 256 |
| FP04 arithmetic with native providers | 20 | 73,984 | 64,800,008 |
| FP05 integer and format conversions | 108 | 20,444 | 1,506,244 |
| FP06 Rust and AnkaCC calls | 12 | 533 | 405,096 |
| Floating-point relay and pair swap | 5 | 29 | 1,051 |
| NonZero controls | 12 | 1,136 | 151,134 |
| Byte swaps, enums and status results | 18 | 544 | 42,229 |

The [per-image report](evidence/fp07/images.tsv) records SHA-256 for each
linked file and its ordered input and reference result rows. The FP06 files
must also match the original twelve files under `target/rs03/fp06/` byte
for byte. They include the protected write of 93 through a pointer passed
from C to Rust to C, and all 400 binary128 additions through the mixed chain.

## Reproduce

Use sibling checkouts of anka, anka-cranelift and anka-qemu with the pinned
RS01 toolchain and existing Wasmtime backend. From anka-cranelift run

```sh
(cd ../anka-qemu && bash qemu/standalone.sh)
python3 -Bu scripts/check-rs03.py
python3 -Bu scripts/check-fp07.py
```

The second command builds the objects and runs their existing linker and
Anka64Core tests, including independent expected-value checks. The
[capture code](../compiler/fp07/capture.rs) writes each complete image and
its actual reference rows to `target/rs03/fp07/`. Regenerate these after a
compiler or linker change. The third command can then run repeatedly. It
checks the RS03 manifest, inspects the standalone QEMU link for bridge
dependencies, builds the [MCPUR2 driver](../mcpur2/examples/fp07.rs) and
compares both machines with the reference. A different default corpus
requires review of `target/fp07/images.tsv` against the checked-in report.

## Comparison boundary

Each process loads one unchanged linked image at entry zero. Only R0–R9
are supplied on stdin, in hexadecimal. The board resets the stack and
register state between cases. Each machine executes integer instructions,
including the software helpers, and follows its own branches and calls.
The stop point is the root PUNFRAME immediately before the outer RET.
Nested returns execute normally.

For each row the checker compares the stop PC, retired instruction count,
a 64-bit path checksum and all defined output words. Starting at zero, the
checksum rotates left by seven and XORs the pre-instruction PC at each step.
It is a diagnostic for control-flow differences. It does not establish
equality of every intermediate CPU state. Outputs are R0, also R1 for a
wide result or pair, and R2 for the observed byte in the pointer test or a binary128 status.
Only the comparison process sees the expected rows.

## Machine scope and gaps

The original two-function profile and 4 KiB code limit could not admit
these fixtures. The largest code region is 16,624 bytes for binary128
division. The separate profiles allow 32 KiB of immutable code, a 64 KiB
linked file, 16 frames and a 4 KiB stack. They read v7 local layouts and
TC144 register signatures, support mixed local sizes, aligned protected
pairs, unaligned binary128 lanes, PARG snapshots and nested returns.

* Standalone QEMU uses the anka64-linked board in ANKA_FP07 mode. TCG
  dispatches one instruction per block to the protected helper. The helper
  checks the fetched word against the immutable image, including on a TB hit.
* [MCPUR2](../mcpur2/src/boot/entry/protected/replay.rs) uses sealed Fabric
  fetches, stack transactions, CPU pair tags and the existing scalar and
  return-stack machinery. Its fixture decoder adds XOR, arithmetic right
  shift and unsigned division. The fixed code window cannot migrate.

No executed instruction was missing. Both machines reject truncated metadata,
an untagged local access, an uninitialized read and excess upper f32 bits.
A 32-byte local must be scalar and aligned to 16 bytes. Three additional
controls reject a 31-byte cell, weaker alignment and a 32-byte pointer spill.
These profiles rely on reference admission and link-time type checks.
They do not implement general TC144 validation, packet arguments, indirect
calls, trap service or OS boot. The dormant trap paths in the NonZero
fixtures are outside the comparison. There is no host floating-point
fallback. This is software execution evidence, with no FPGA timing claim.

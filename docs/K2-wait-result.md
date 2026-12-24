# K2 · Compiling the kernel's wait-result encoder

The first callable kernel module is [encode_wait_result.aom](evidence/k2/encode_wait_result.aom).
It contains 140 bytes of Anka64 code (35 instructions), a protected v7
manifest and one typed export in a 600-byte AOM v6 module. See the
[compiler IR](evidence/k2/encode_wait_result.clif) and
[decoded instructions](evidence/k2/encode_wait_result.asm).

## Where the compiler connects

[check-wait.py](../scripts/check-wait.py) builds a private copy of
rustc_codegen_cranelift with the [C03 port](C03-integration.md) in the
same Cargo dependency graph. It runs Cargo on the full local Anka library
with that backend. The [hook](../scripts/k2/hook.rs) runs at the CLIF
verification point in base.rs, before host code generation. It selects
the local Rust instance `anka::anka64::os::encode_wait_result`, checks
the shared reference and tuple types using rustc's FnAbi, and passes
the in-memory Cranelift Function to [Anka lowering](../scripts/k2/wait.rs).
Host compilation continues. The AOM is a separate compiler output.
Neither the host object nor the CLIF text supplies instructions to the emitter.

This first lowering recognizes the verified match, follows its jump table,
checks the reference's stack round trip and reads the return constants
from each arm. It rejects unfamiliar control flow or load provenance.
It uses fixed registers for this leaf and reuses C03's checked frame,
[typed module writer](../scripts/c03_2/aom.rs) and protected link checks.
General VCode allocation for Rust functions, a registered Anka target,
a target sysroot and per-codegen-unit AOM emission remain open.

## Calling the module

The host layout is checked for this enum only. The caller builds an
aligned two-word input record in guest memory. Word zero is the full
64-bit discriminant. Word one holds the u64 payload for Exited.
The compiler checks size 16, alignment 8, payload offset 8, variant order,
types and discriminants. No host address enters guest memory.

| Anka64 boundary | Meaning |
| --- | --- |
| R0:R1 on entry | Protected pointer to the record |
| R2:R3 on entry | Protected pointer to writable detail storage |
| R0 on return | Scalar result tag |
| Detail word | Exit code for Exited, zero for the other three legal variants |

The AOM signature is `int encode_wait_result(int *record, int *detail)`
in AnkaCC terms (return type 1, parameters 1001 and 1001).
This adapter preserves both values of the Rust tuple. The callee uses
PREAD for the discriminant, PADD and PREAD for the exit payload only,
and PWRITE for detail. Full-width comparisons prevent high bits from
aliasing a valid tag. For invalid external records the adapter returns
u64::MAX and leaves detail untouched. Rust has no legal enum value for
these inputs. This boundary policy leaves WAIT, TRAP and ERET unchanged.

## Rebuild the compiler output

Use the sibling Anka working tree, the Wasmtime revision pinned in
[check-c03.py](../scripts/check-c03.py), and the x86_64 Apple Darwin
nightly at rustc e7d44143a12a526488e4f0c0d7ea8e62a4fe9354 with Cranelift
0.127.0. Cargo uses cached dependencies and locked manifests offline.
With matching rustc-dev installed, omit the archive argument. Otherwise
use the [matching component archive](https://static.rust-lang.org/dist/2025-12-25/rustc-dev-nightly-x86_64-apple-darwin.tar.xz).
The runner checks its digest and builds a temporary sysroot.

```sh
python3 -B scripts/check-wait.py --rustc-dev target/k2/rustc-dev.tar.xz
cmp target/k2/encode_wait_result.aom docs/evidence/k2/encode_wait_result.aom
python3 -B scripts/check-c03.py --aom --verify-port
```

The recorded input was the local Anka tree at e9d0084 with working changes.
The SHA-256 of src/anka64/os.rs was
`0e77a6d45b738581cf9d6619996571c4c3a5afb7200086cf4da100f5849ddad4`.
The module SHA-256 was
`f8ebafe3ab74cd1f3b6c809125bd3ca41ff65bad43c537484423e87bf6b4919a`.
Recheck the source and compiler pins before interpreting a future mismatch.

The [execution tests](../scripts/k2/tests.rs) link a protected caller
with ankald in both orders. Each order checks exits 0, 42, 2⁶³ and
u64::MAX, all three other variants and invalid discriminants 4, 2³²
and u64::MAX. Valid cases use the original Rust function as oracle
through a private test wrapper in a temporary copy. Tests check frame
retirement and stack restoration. Three further runs strip the pointer
tag before each distinct read or write while preserving its bits.
Each must fault at that instruction without changing registers, frame
state or stack bytes. Separate compiler controls change a result constant,
replace the reference with a scalar and remove the match.

## MCPUR2 replay

The saved encoder passed [acceptance level 4](../mcpur2/os-boot-plan.md#native-binary-acceptance).
Run the following commands from the repository root to test the existing
bytes. Cargo builds only MCPUR2 and its tests. No compiler backend, Anka
checkout, linker or kernel rebuild is needed for replay.

```sh
shasum -a 256 docs/evidence/k2/*.aom docs/evidence/k2/*.bin
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --test wait_result -- --nocapture
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --lib linked_access_requires_live_tags_and_stack_generation
python3 -B mcpur2/check-cpu.py
```

The original compilation saved the AOM. For this replay we linked that
same AOM with the [protected caller](evidence/k2/caller.aom) from the
reference tests. We saved both ankald outputs during the MCPUR run and
used the resulting files unchanged on MCPUR2. Each file contains 196
code bytes, four alignment bytes and 344 metadata bytes. The isolated
checker pins the AOM and both image hashes.

| Linked file | Caller entry | Encoder entry | SHA-256 |
| --- | ---: | ---: | --- |
| [Encoder first](evidence/k2/encoder-first.bin) | 140 | 0 | `55b72c56552b1df65e5fb223b54a3f35e9346849ab7d5244e927588d314ef3f4` |
| [Caller first](evidence/k2/caller-first.bin) | 0 | 56 | `3b844a25b6b5d62394c9109969a3fca0ff3fc869f4992e36b26fec770f71a114` |

The encoder-first image preserves all 140 encoder bytes at AOM offsets
112–251. In the other order ankald changes one byte to select frame 1
instead of frame 0. The [execution test](../mcpur2/tests/wait_result.rs)
checks both layouts and every fetched word. Each layout passed all ten
cases and exercised all 35 encoder instructions. For Exited(42), 24
instructions including the caller returned tag 0 and detail 42. The
callee executed RET, the caller read the detail and retired its frame.
Both machines stop at the outer RET before executing it because the
test supplies no enclosing call. Call depth returned to zero, SP to
0x2000 and FP to zero. No live register tags or stack data remained.

The [standalone MCPUR2 profile](../mcpur2/src/boot/entry/protected/linked.rs)
accepts two v7 frame descriptors with contiguous 16-byte locals and
empty auxiliary tables. It seals the code, provisions R8 and R9 with
scalar inputs and uses the CPU and Fabric to execute the caller and leaf.
The caller constructs both protected arguments. Six fault tests independently
drop the tag or change the stack generation at each of the two PREADs
and the PWRITE. The accesses fail before the CPU or stack changes.
A malformed local offset and a CALL bypassing PFRAME also fail.

This tests function execution on a provisioned machine. The ROM loader,
WAIT syscall, complete kernel boot, bridge-free QEMU and FPGA remain
outside this result.

## Standalone QEMU replay

The same linked files subsequently passed [level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance)
on the anka64-linked board. Run `bash qemu/standalone.sh` in the sibling
anka-qemu repository. Its standalone target excludes the Rust execution
and kernel bridges. The checker inspects the build and executable symbols,
pins both linked images and the AOM, and checks every executed instruction
word. No kernel recompilation or linking took place during replay.

All 20 results and 12 precise fault injections passed. Both orders
covered all 35 encoder instructions. With Exited(42), the unchanged
encoder-first image entered at 140, called address zero and reached the
outer RET at 192 after 24 steps with R0=0 and R5=42. This covers the
two-frame hardware profile only. FPGA validation remains open.

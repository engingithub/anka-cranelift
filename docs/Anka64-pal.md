# Anka64 PAL with protected stdout and process exit

The [Rust crate](../compiler/anka64/anka_pal.rs) owns stdout, exit and abort.
It includes 17 functions extracted from the pinned Rust unsupported modules.
Flush is a local no-op because writes are synchronous. The other three
Anka functions call compiler bindings directly. No Xous IPC or Motor
runtime is linked.

## Reproduce

Use the [K2 compiler prerequisites](K2-wait-result.md) and the standalone
anka-qemu build in the sibling repository. From anka-cranelift run

```sh
python3 -B scripts/check-anka-pal.py --rustc-dev target/k2/rustc-dev.tar.xz
(cd target/anka-pal && shasum -a 256 -c SHA256SUMS)
```

The [driver](../scripts/check-anka-pal.py) checks both Rust source hashes,
stages cg_clif with the project's patched Wasmtime codegen, and cross-compiles
one crate on the host. The [hook](../compiler/anka64/hook.rs) checks the
source and Rust signatures. The [write lowerer](../compiler/anka64/lower.rs)
checks the binding, slice operands and return path in verified CLIF.
Dynamic exit reuses the [Motor exit lowering](../compiler/motor/lower.rs)
with the Anka symbol. Abort uses the [constant exit lowering](../compiler/xous/abort.rs).
The compiler rejects source substitutions that discard the write or fix
the exit status at 101.

Each of the 21 native AOM leaves is linked with a protected caller by
guest ankald. The root output contains the write image and separate exit
and abort directories. The fallback directory contains the 17 extracted
functions and the synchronous flush. All 18 of these leaf AOMs matched
the [unsupported baseline](Unsupported-pal.md) byte for byte.

## Standalone QEMU evidence

| Board path | Cases | Observations |
| --- | ---: | --- |
| K3 SYS_WRITE | 25 | 24 write cases plus a QEMU-only caller with its pointer tag removed |
| K4P SYS_EXIT | 6 | Two jobs each for abort, ordinary exit and boundary codes, with and without preemption |
| K2 returns | 19 | EOF, no-op flush, error kinds, thread and OS queries |
| K4P fallback panics | 4 | Sleep and clock reads terminate with 101 under both scheduler settings |

MCPUR2 replayed 53 of the 54 runs, including 6,017 instruction fetches
for the 24 standard write cases. The extra QEMU control preserved cursor
bits while clearing the tag. The service denied the write without UART output.

The write caller constructs a protected reference in R2:R3. R4 carries
the length. For the eight-byte case, write8.txt contains
`UART 416e6b613634210a` (Anka64! followed by a newline) and
`EXIT 32 321 8 0`. The bounds, quota and revocation cases return
u64::MAX with no bytes published. The empty write returns zero without
trapping. This service supports up to eight bytes per call.

The exit caller supplies an i32. Its low 32 bits reach R1 before SYS_EXIT.
The same binary produced `EXITP 0 42 73` and `EXITP 20 42 73`.
The first number counts interrupts. The boundary pair returned 0 and
4294967295. Only the explicit abort and panic paths select status 101.

## Scope

K3 and K4P run separate linked images under different supervisors.
A single process writing and then exiting under one supervisor remains
an integration step. Host std supplies type checking. The guest uses
specialized scalar results and omits ignored fallback inputs. Full
Rust Result layout, general code generation, an Anka64 sysroot and
guest rustc remain open work.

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

## One Rust guest, one supervisor

The same driver also builds [guest.rs](../compiler/anka64/guest.rs) against
the Anka PAL and writes the linked images to `target/anka-pal/guest/`.
The guest writes its own eight-byte literal through `std::io::Write` on
the PAL's Stdout. It calls `exit(0)` on `Ok(8)` and `exit(1)` otherwise.
Both traps enter the same supervisor at 0x4198 in a single boot.

The [compiler hook](../compiler/anka64/guest_hook.rs) reads the literal
from Rust MIR. The [lowerer](../compiler/anka64/guest_lower.rs) checks
the pinned call patterns, takes both status constants from CLIF, emits
four protected halfword stores and calls the native stdout object.
The message and length come from guest code. The host passes zero in
R8 and R9. The board admits exactly two protected ranges, so main uses
the shared inline exit sequence. The 152-byte code region has one
typed CALL relocation. The host rlib supplies Rust type and symbol
information during cross-compilation.

The [supervisor builder](../compiler/anka64/guest_link.rs) preserves
the [K3](K3-service.md) startup and PC-relative write handler. It adds
17 native instructions at the vector to handle the protected SYS_EXIT
case in Anka os.rs. An untagged R0 selecting exit causes the supervisor
to save R1 in the final private scratch word and halt the single job.
Other requests continue to the existing dispatch. This small assembly
adapter implements the exit decision for one job. Full process cleanup,
scheduling and parent notification remain outside the test.

| Trace | UART bytes | Guest exit | Final supervisor PC | Fetches |
| --- | --- | ---: | --- | ---: |
| success.txt | `416e6b613634210a` | 0 | 0x41d8 | 353 |
| quota.txt | none | 1 | 0x41d4 | 199 |
| revoked.txt | none | 1 | 0x41d4 | 292 |

Each run uses the same user and supervisor binaries. The denial cases
set prior usage to 65,529 bytes or revoke the span after four reads.
The guest traps at 0x8c, resumes via ERET at 0x90, returns to main and
traps at 0x60. The second trap never resumes. QEMU reports `STOP 3`
for supervisor HALT regardless of guest status. Distinct terminal PCs
identify the status in the trace. The [MCPUR2 replay](../compiler/anka64/guest_compare.rs)
checks every fetched PC and instruction, the protected slice, both
syscall selectors, the write result, the exit argument, the status
reloaded by the supervisor and the exact output.

To replay just the successful boot after the build, run from the repo root

```sh
d="$PWD/target/anka-pal/guest"
ANKA_SUPERVISOR="$d/kernel.bin" ANKA_VECTOR=408 ANKA_ENTRY=0 ANKA_CODE_SIZE=152 \
ANKA_R0=99 ANKA_R1=55 ANKA_R4=63 ANKA_R5=44 ANKA_R8=0 ANKA_R9=0 \
ANKA_USED=0 ANKA_REVOKE=0 ANKA_BOOT0=0 ANKA_BOOT1=1 ANKA_BOOT2=152 \
ANKA_BOOT3=0 ANKA_BOOT4=0 ANKA_BOOT5="$(wc -c < "$d/user.bin" | tr -d ' ')" \
ANKA_BOOT6=152 ANKA_BOOT7=1 \
../anka-qemu/build/standalone/out/qemu-system-anka64 -M anka64-linked \
  -cpu anka64 -accel tcg -display none -nodefaults -kernel "$d/user.bin"
```

## Scope

The combined test uses a specialized lowering of this Rust program.
The individual leaf checks continue to use K2, K3 and K4P. Host std
supplies type checking. Full Rust Result layout, general code generation,
an Anka64 sysroot and guest rustc remain open work.

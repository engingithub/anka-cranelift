# Motor OS PAL on native Anka64

The [build driver](../scripts/check-motor-pal.py) extracts three functions
from the pinned rust-src tree. It builds a private K2 rustc_codegen_cranelift
against the C03 Wasmtime codegen patch and links protected AOM v6 outputs
using guest ankald. Run from anka-cranelift with the [K2 prerequisites](K2-wait-result.md)
and sibling standalone anka-qemu build.

```sh
python3 -B scripts/check-motor-pal.py --rustc-dev target/k2/rustc-dev.tar.xz
(cd target/motor-pal && shasum -a 256 -c SHA256SUMS)
```

Omit the archive argument if matching rustc-dev sources are installed.
Use `--out` for a separate output directory. The build uses local dependencies.
The declaration shim was checked against the Rust library lockfile's
moto-rt 0.15.2 crate, SHA-256
`0bf4bc387d3b3502cb92c09ec980cca909b94978e144c61da8319ecf4bc8d031`.
It keeps the three Rust function bodies and substitutes Anka bindings for
Motor runtime calls. The build uses host std for type checking. It requires
neither a running Motor system nor its vDSO.

## What was compiled

The [hook](../compiler/motor/hook.rs) checks the pinned source and the
Rust signatures. The [lowerer](../compiler/motor/lower.rs) checks the
verified in-memory CLIF before emitting native instructions.

| Source under library/std/src/sys | Output | Anka behavior |
| --- | --- | --- |
| stdio/motor.rs, Stdout::write | stdout_write.aom, 496 B | Require FD_STDOUT = 1 and the original slice data and length. Use a tagged R2:R3 pair and R4 byte count for SYS_WRITE. |
| pal/motor/os.rs, exit | motor_exit.aom, 496 B | Carry the caller's i32 from R0 into R1 through a private four-byte local, then issue SYS_EXIT. |
| pal/motor/mod.rs, abort_internal | abort_internal.aom, 488 B | Recognize the abort intrinsic's user2 trap. Apply the Anka test policy of terminating this job with status 101. |

Motor's abort intrinsic carries no status. The 101 convention is a target
choice. The separate exit function preserves the low 32 bits, including
0xffffffff for -1. The stdout and abort AOMs match the corresponding Xous
outputs byte for byte. Each frontend independently checks its source and
IR before calling the shared Anka emitters.

## Execution evidence

The [stdout cases](Xous-stdout.md) use the same bounded K3 service and
protected caller as Xous. They cover zero through eight bytes, binary
data, a subslice, quota, invalid spans and revocation. The eight-byte
case publishes `Anka64!\n` and returns 8. MCPUR2 matches 6,017 fetches
in 24 cases. One additional QEMU case clears the pointer tag without
changing its cursor and observes denial with no UART bytes.

The [terminal callers](../compiler/motor/link.rs) and [K4P supervisor](K4P-protected-switches.md)
use separate linked images. The same exit binary runs both ordinary and
boundary codes. The [MCPUR2 replay](../compiler/motor/compare.rs) checks
the PC, instruction word, frame state, interrupts and retired statuses
against standalone TCG for all six runs.

| Jobs | Without preemption | With preemption |
| --- | --- | --- |
| Abort | EXITP 0 101 101 | EXITP 10 101 101 |
| Exit | EXITP 0 42 73 | EXITP 20 42 73 |
| Exit boundaries | EXITP 0 0 4294967295 | EXITP 20 0 4294967295 |

The compiler rejects changed descriptor, buffer, status forwarding and
abort behavior. Output includes the extracted source, CLIF, AOMs, linked
images, disassembly, traces and hashes. The stdout interface returns a
scalar byte count or u64::MAX on denial. Full Rust io::Result and Motor
error mapping, larger writes, flush, motor_start, allocation, threads
and the rest of std remain outside these three projections.

## Rechecking the shared emitters

After running the [Xous abort](Xous-abort.md) and [Xous stdout](Xous-stdout.md)
drivers, compare the leaf objects directly. Both comparisons succeeded
on nightly e7d44143a. The separate Motor exit path needs its own test
because the caller supplies the status at runtime.

```sh
cmp target/xous-abort/original/abort_internal.aom target/motor-pal/abort_internal.aom
cmp target/xous-stdout/stdout_write.aom target/motor-pal/stdout_write.aom
```

# Rust unsupported fallbacks on Anka64

Run from anka-cranelift with the [K2 prerequisites](K2-wait-result.md)
and a standalone build of sibling anka-qemu.

```sh
python3 -B scripts/check-unsupported-pal.py --rustc-dev target/k2/rustc-dev.tar.xz
(cd target/unsupported-pal && shasum -a 256 -c SHA256SUMS)
```

The [driver](../scripts/check-unsupported-pal.py) extracts 21 functions
from the pinned nightly's library/std/src/sys tree. Common, OS and time
functions live under pal/unsupported. The other subsystems select separate
unsupported modules. The driver pins the generated source, checks host
behavior, builds a private K2 cg_clif against the patched Wasmtime backend
and uses guest ankald to link each native AOM with a protected caller.
Changes to the buffer length expression or error kind must fail the
source check before any AOM is emitted.

## Guest behavior

| Functions | Expected outcome |
| --- | --- |
| getcwd, current_exe, fs_exists, fs_unlink, lookup_host, hostname, pipe, process_output | Unsupported, R0 = -1 |
| available_parallelism | NotFound, R0 = -2 |
| current_os_id, errno, is_interrupted | None, zero and false respectively, R0 = 0 |
| cleanup, yield_now, stdout_flush | No operation or successful flush, R0 = 0 |
| stdin_read | EOF, R0 = 0 |
| stdout_write | R0 = byte count, no SYS_WRITE |
| abort_internal, exit | Abort. The Rust exit stub ignores its argument. |
| sleep, instant_now | Panic. No timer or clock service. |

The [lowerer](../compiler/unsupported/lower.rs) specializes verified CLIF
for these exact bodies. The guest uses a single scalar to report outcomes
and omits unused arguments except for the stdio slice probes. These keep
a receiver token in R0, a protected reference in R2:R3 and length in R4.
The caller passes lengths 0, 1, 4 and 8. The leaves never access the buffer.
The private Rust error constants are represented by their public error
kinds. Host std supplies types, including opaque process types, with local
stand-ins for private PAL types. For constants stored in host allocations
the specialization uses the pinned function's known outcome, checked
separately by the [host oracle](../compiler/unsupported/oracle.rs).

The 23 K2 return traces check steps, frame and call depths, final results
and cleanup against MCPUR2. The eight K4P runs each use two protected
jobs with quantum 0 or 1. Panic and abort use Anka's SYS_EXIT(101)
policy. The [shared terminal verifier](../compiler/motor/compare.rs)
compares user and supervisor fetches and final statuses with MCPUR2.
The output includes CLIF, AOMs, linked images, assembly, traces and hashes.

This covers selected fallback semantics. Building a full Anka64 std
still needs target selection, general Rust ABI and type layout support,
and working runtime services for the functionality rustc relies on.

## What the traces establish

On nightly e7d44143a, 17 returning functions produced 23 runs. Each of
the two slice functions ran four times and the other 15 ran once.
The four diverging functions added eight runs. All 31 standalone QEMU
runs matched MCPUR2.

| Trace under target/unsupported-pal | Observed final line |
| --- | --- |
| stdout_write/n8.txt | `EXIT 36 15 8 0` |
| stdin_read/n8.txt | `EXIT 36 13 0 0` |
| exit/q0.txt | `EXITP 0 101 101` |
| exit/q1.txt | `EXITP 10 101 101` |

The eight-byte write returned 8 without a trap or UART output. A smoke
test that checks only the byte count would also pass with diagnostics
silently discarded. Require the expected UART bytes when testing the
real Anka stdout service. Likewise, test a non-101 exit code to catch
accidental selection of the aborting fallback.

The host oracle checks the returning bodies and catches both panics.
It skips the two aborting functions. The guest tests check termination
under the selected policy. They do not test panic formatting or unwinding.

# Xous abort_internal on Anka64

The [compiler check](../scripts/check-xous-abort.py) extracts the unmodified
body of `abort_internal() -> !` from the pinned rust-src file
`library/std/src/sys/pal/xous/mod.rs`. It adds a stable export name and
provides an Anka exit binding in a small no_std crate. The RISC-V ecall
implementation stays outside the build.

Run from anka-cranelift with the [K2 compiler prerequisites](K2-wait-result.md)
and the sibling anka-qemu standalone build. Omit --rustc-dev if the pinned
compiler sources are already installed.

```sh
python3 -B scripts/check-xous-abort.py --rustc-dev target/k2/rustc-dev.tar.xz
(cd target/xous-abort && shasum -a 256 -c SHA256SUMS)
```

The [hook](../compiler/xous/hook.rs) runs in private rustc_codegen_cranelift
after CLIF verification with the same patched Wasmtime v40.0.0 as K2.
It checks the Rust signature and direct foreign call. The
[lowerer](../compiler/xous/abort.rs) matches the in-memory call target
to anka_sys_exit and takes its u32 constant from the verified CLIF.
Only nonnegative values fitting a signed 18-bit MOVI are admitted.
The compiler emits a 488-byte protected AOM v6 with a v7 frame.
The host object and textual CLIF are never inputs to ankald.

The [link test](../compiler/xous/link.rs) builds a protected entry stub and
calls guest ankald on main.aom and original/abort_internal.aom.
The 392-byte user.bin contains 44 code bytes. CALL at 0x04 enters
abort_internal at 0x10. MOVI puts 101 in R1 and SYS_EXIT in R0.
TRAP 0 at 0x1c transfers control to the existing [K4P supervisor](K4P-protected-switches.md).
A self-branch prevents returning if the supervisor incorrectly resumes
the caller. The final PUNFRAME and RET satisfy the v7 frame validator.

## Results

Both pre-admitted jobs start with unrelated inputs 41 and 42. The
standalone QEMU checker inspects the build graph and symbols for bridge
dependencies. Each job must fetch the compiled status instruction and
trap with both protected frames live. The guest supervisor records the
results and discards both banks. EXITP reports interrupts and both
statuses. The host QEMU process exits successfully.

| Rust source | Timer quantum | QEMU result | MCPUR2 matching fetches |
| --- | ---: | --- | ---: |
| Original exit(101) | 0 | EXITP 0 101 101 | 195 |
| Original exit(101) | 1 | EXITP 10 101 101 | 1095 |
| Control exit(73) | 0 | EXITP 0 73 73 | 195 |
| Control exit(73) | 1 | EXITP 10 73 73 | 1095 |

The compiler rejects a different exit binding, a u64 parameter and the
constant 131072. The optional independent replay checks the guest and
supervisor PCs, words, user frame state, interrupt count and results.

```sh
cargo build --offline --locked --release --manifest-path mcpur2/Cargo.toml
rustc --edition 2021 compiler/xous/compare.rs --extern mcpur2=mcpur2/target/release/libmcpur2.rlib -o target/xous-abort-compare
target/xous-abort-compare target/xous-abort
```

The original AOM SHA-256 is
`1c9a1382e9cfb05a65f56e0b11baae8ce4b7a9d516b51e9ef70aaeeab98d9fc9`.
The linked user image SHA-256 is
`0959dd2fccbbb0e9a5e82f1922c1932acca212b5092a24dba797085cbb1eb46c`.
The output directory includes source, CLIF, AOM, disassembly, traces
and hashes. This is a host cross-build of one PAL function. The rest of
std, general Rust calls and guest rustc remain open.

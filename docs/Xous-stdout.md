# Xous Stdout::write on standalone Anka64

The [build driver](../scripts/check-xous-stdout.py) cross-compiles a bounded
specialization of the pinned Rust Xous `impl io::Write for Stdout`.
Standalone QEMU runs the resulting protected user code and the existing
[K3 guest supervisor](K3-service.md). A successful eight-byte write has
the following UART and terminal records.

```text
UART 416e6b613634210a
EXIT 32 321 8 0
```

The bytes are `Anka64!\n`. The root return boundary is PC 32 after 321
steps, with the byte count in R0 and zero in R5. UART is the board's
record of the transaction published by ERET.

## Reproduce

Use the [K2 toolchain](K2-wait-result.md) and the sibling standalone
anka-qemu build. Run from anka-cranelift. The script checks the QEMU
build graph, link inputs and symbols for bridge dependencies. Omit the
archive option if matching rustc-dev sources are installed.

```sh
python3 -B scripts/check-xous-stdout.py --rustc-dev target/k2/rustc-dev.tar.xz
(cd target/xous-stdout && shasum -a 256 -c SHA256SUMS)
```

Use `--out` to keep runs separate. The output includes the compiler
input, MIR call names, diagnostic CLIF, two AOMs, the linked image,
disassembly, QEMU logs and hashes. Each cases.tsv row records a name,
payload word, cursor offset, length, prior sink occupancy, revocation
point and expected scalar result.

## Compiler boundary

The driver extracts the trait implementation from rust-src
`library/std/src/sys/stdio/xous.rs` and LogLend from
`library/std/src/os/xous/services/log.rs`. It retains the write body,
adds a stable export name and uses standalone declarations for the
log_server and lend calls. The host std supplies the Rust trait and types.
The [hook](../compiler/xous/stdout_hook.rs) checks the reviewed source,
Rust receiver, shared byte slice, return type and MIR calls. The private
K2 cg_clif backend and C03 probe share the patched Wasmtime Cranelift.

The [lowerer](../compiler/xous/stdout.rs) checks verified in-memory
CLIF including the slice operands to chunks, the iterator's pointer and
length, the log binding and the StandardOutput channel. In the K3 domain
there is at most one nonempty chunk. Anka reads the original protected
slice synchronously. This eliminates the Xous 4096-byte copy and server
IPC. Empty writes return zero without trapping. The guest ABI exposes
a scalar count or u64::MAX on denial. It does not implement the Rust
io::Result layout, Xous unwrap panic behavior or multiple chunks.

The [caller and linker](../compiler/xous/stdout_link.rs) use AOM v6
with v7 protected frames. The import and export agree on [1, 1002, 1].
The zero-sized receiver has an unused scalar slot. PLOCAL and PWRITE
initialize a caller local, PADD selects its byte offset and CALL transfers
control to the compiled function at PC 36. R2:R3 carry the tagged pointer
and R4 carries the length. The leaf sets R0 to SYS_WRITE, clears R1 and
R5, and issues TRAP 0 at PC 64. The harness starts these three registers
at 99, 55 and 44. ERET resumes at PC 68. The caller reads the original
word before frame retirement. No host pointer bits confer authority.

## Evidence

- The compiled stdout_write.aom is 496 bytes. Its SHA-256 is
  `19648c9cfab590a791d34564c511266597da5d497fc555be2570ff4d0bc54d9d`.
- Guest ankald links 76 code bytes into a 424-byte user.bin. Its SHA-256 is
  `6fb9a2e807a7c489df2a2af05540d775df8e2377a94db4a2557988a11c6ac261`.
- QEMU checks lengths 0 through 8, binary data, a nonzero cursor yielding
  `ka64`, exact quota, over-quota, uninitialized bytes, a span crossing the
  local boundary, a nine-byte request and revocation after each byte.
  Denials publish no bytes. The [MCPUR2 comparison](../compiler/xous/stdout_compare.rs)
  matches all 6,017 instruction fetches across these 24 cases and checks
  tags, arguments, ERET, output and retirement.
- A separate QEMU control replaces PADD +0 in the caller with MOVI R3,0.
  The numeric cursor stays zero and its tag is lost. SYS_WRITE denies it.
- Changing the Rust channel to stderr, substituting a constant length or
  altering the byte copy is rejected before writing the AOM.

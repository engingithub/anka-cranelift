# SH07 · From the guest console to a guest-controlled build

The former .19.01 prototype remains available for reference. Its built-ins
exercise console I/O. The [interactive QEMU test](../docs/Interactive-QEMU.md)
requires a persistent guest shell launching distinct processes. SH07 builds
on that system to run the compilation tools inside the guest.

The [SH07 and C03.16 objectives](../docs/Anka64-self-hosting.md) converge
on one test. A user edits two source files in the guest, builds them,
runs the result, breaks an import and sees diagnostics. The failed build
cannot run the preceding output. The host supplies console bytes and
device backing. The guest chooses the next tool and transfers artifacts.

## SH07.1 · Console input and a first command loop

Run from the repository root. Redirect the instruction trace to keep the
terminal usable.

```sh
cargo build --locked --offline --release --manifest-path mcpur2/Cargo.toml
mcpur2/target/release/mcpur2 --rom --console --stdin --budget 1000000 \
  mcpur2/evidence/shell.rom 2> /tmp/mcpur2-shell.trace
```

Type `help`, `echo Anka64` and `exit`. With normal terminal input echo the
session looks like this.

```text
anka> help
help echo exit
anka> echo Anka64
Anka64
anka> exit
```

For an exact byte test, pipe the commands into the same executable.

```sh
printf 'help\necho Anka64\nexit\n' | mcpur2/target/release/mcpur2 \
  --rom --console --stdin --budget 5000 mcpur2/evidence/shell.rom \
  2> /tmp/mcpur2-shell.trace
```

The guest consumed 22 bytes, transmitted 40 bytes and completed 62
TRAP/ERET pairs. Piped input has no terminal echo. The guest never
prints the input automatically. The host terminal can echo keystrokes
before the guest receives the line.

The [builder](../examples/link_boot/shell.rs) assembles two AOMs and uses
ankald ahead of boot. The 944-byte ROM1 contains a 100-byte supervisor
and 804-byte user shell. Vector PC is 0, reset PC is 72, user PC is 0.
The [receive port](../docs/adr/0012-console-input.md) supplies bytes to
guest code. Prompt, request validation, parsing and diagnostics all run
as Anka64 instructions. Command input occupies 64 scalar words within
the user's private stack. This prototype accepts up to 64 printable
ASCII bytes and handles LF, CR and CRLF. Overflow and invalid bytes
discard the whole line. EOF discards partial input. There is no quoting,
command history, file access or external command execution yet.

This separate scalar ROM isolates the console contract. It neither boots
the protected .18 init nor grants installed authority. The earlier
[admission](admission.md) and [BA155](ba155.md) profiles remain separate
regression checks. Do not treat the development prompt as a login.

### Evidence

```sh
cargo test --offline --locked --manifest-path mcpur2/Cargo.toml --all-targets
python3 -B mcpur2/check-cpu.py
# Requires the sibling Anka sources to regenerate and compare the ROM
cargo run --release --locked --offline --example link_boot -- --shell
```

The [shell tests](tests/shell.rs) cover command boundaries, trailing
input after exit, invalid transport accesses, pending input and EOF.
Unit tests cover all byte values and authentication before consumption.
SHA-256 of shell.rom is
`22d8fa3cecde35aef28d768f48dc0f2ad5613427451174dfdf140547b5d3e62d`.

## Proposed remaining sequence

| Step | Acceptance test |
| --- | --- |
| SH07.2 · Protected process I/O | Run the command loop as an admitted process. Bind input and output to the authorized foreground context. A blocked reader yields. A revoked or background reader consumes nothing. |
| SH07.3 · Guest files and editing | Extend the .17 driver beyond reset. Create, edit, list and read two sources across reboot. Exercise short writes, full media and recovery. |
| SH07.4 · Tool execution | Provision headers, preprocessor, AnkaCC and ankald. Audit generated instructions and selected Anka application, stdio, compiler, linker and storage policies. Launch a tool with bounded streams, wait and collect its exit. |
| SH07.5 · Guest build driver | Freeze a source generation, preprocess and compile both modules, link, validate and launch the exact new artifact. The host cannot choose the next phase or exchange files. |
| SH07.6 · Failure and recovery | Invalidate the runnable build on a new attempt. Inject missing imports, malformed metadata, interrupted writes and exhausted budgets. Verify diagnostics, refusal of stale output across reboot and a successful corrected rebuild. |

Preserve an explicit distinction between a last-known-good installed
system and the result of the latest build. Recovery must never silently
select a previous executable as the output of a failed attempt. Rebuilding
CC2 across reboot belongs to .20. Rebuilding the complete Rust kernel
and drivers remains the later self-hosting objective.

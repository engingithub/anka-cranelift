# MCPUR2.07 · Booting a linked guest kernel

The [96-byte ROM](evidence/boot.rom) boots a 40-byte kernel and a
16-byte user image. The [recorded trace](evidence/boot.txt) contains
13 executed instructions. Seven supervisor instructions establish the
first user context. The user then executes TRAP 7, the handler writes
its private stack and returns 40 through ERET, and the resumed user adds
two and halts with R0 = 42.

## Run from the repository root

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline -- --rom mcpur2/evidence/boot.rom
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
```

The standalone executable takes only the ROM and an optional instruction
budget. A single budget covers reset, user and handler execution. The
isolated checker builds with a fresh Cargo home and no Anka source tree.

## Build provenance

The [build-only example](../examples/link_boot.rs) uses the sibling Anka
checkout at `10fc2d49808b5d142134bf22d43bb9dcfabef5ef`. It assembles four
scalar AOM v6 modules with Anka's assembler and validates them with its
parser. It builds the guest linker from `ankald.c` using extended CC_B.
Guest ankald lays out the guard and user modules and selects the user
symbol at offset 4. That offset becomes an immediate in the reset code.
Two links of the service and reset modules select their respective symbols
at offsets 0 and 12. Both links must produce identical backing bytes.
The modules have no imports, protected pointer frames or data sections.

Rebuild and compare the ROM byte for byte with the linked fixture using

```sh
cargo run --release --offline --locked --example link_boot
```

Append `-- target/boot.rom` to write a fresh artifact instead. The tested
ROM SHA-256 is `4bf0bd027fa04af05deb4e7c49b2a5a74af6844567fd2cb178ba59f3926a9d2f`.

## Experimental board contract

The [ROM reader and launch device](src/boot/entry/rom.rs) implement a
local MCPUR-2 experiment. No new ISA opcode is allocated. The image starts
with ASCII `MCP2ROM1`, then four little-endian u64 fields for kernel code
length, reset PC, trap vector and user code length. Exact kernel and user
code follow. Both segments must contain whole instructions and fit separate
4 KiB windows. Trusted reset validates the descriptor and seals the code.
The ROM header has no initial user PC, SP, register image or result policy.

| Reset-only ST address | Guest value | Hardware action |
| --- | --- | --- |
| `0x9000` | `0x2000` | Stage an aligned user SP with room for a descending eight-byte store. |
| `0x9008` | 7 | Stage the TRAP number eligible to export scalar R0. |
| `0x9010` | 4 | Check both settings and the full instruction at this user PC, then commit once. |

The device accepts each setting once. The commit consumes the device,
checks Fabric access to the sealed entry and private stack, and initializes
a clean scalar user bank. The user stack maps [0x1000, 0x2000) to backing
at 0x7000. Only SP is nonzero at handoff. The reset CPU's scratch registers
and flags do not cross the boundary. The [TRAP](trap.md) and [ERET](eret.md)
paths handle subsequent transitions. The ROM path never calls the host
fixture launch methods or the sibling Anka OS at execution time.

## Evidence and limits

The [six ROM tests](tests/rom.rs) include these controls.

- Change just the kernel MOVI for the entry to zero. The guard HALT runs
  instead of the user syscall. Changing the SP immediate changes user SP.
- Replace the commit ST with HALT. No user machine is produced.
- Reject malformed geometry, missing settings, duplicate writes, invalid
  stack or entry addresses and a reset ERET. User ST cannot reopen the device.
- Verify exact budget boundaries and all physical fetch addresses through
  return. The isolated checker detects six deliberately weakened ROM rules.

This is a trusted, fixed-layout boot experiment. Geometry checks do not
authenticate firmware. The MMIO contract needs review before adoption in
Anka, QEMU or FPGA hardware. Guest code selects the first user state within
a fixed hardware map. Dynamic process loading, scheduling, general user
stores, filesystem boot and compiling the Rust OS remain open. [MCPUR2.08](guest-policy.md)
exercises allowed and denied services under guest policy.

## Why the first transition differs from ERET

[ADR 0001](../docs/adr/0001-first-user-entry.md) records the decision
and alternatives. Only a later return has a saved caller to validate.

[![Kleis Graph Editor showing successful SH04 return after an event](../docs/images/trap-return-success.png)](../docs/Trap-return.md)

The SH04 screenshot illustrates the return after the first syscall.
The launch device precedes this model. Its evidence is the reset trace
and the guest-only changes in the ROM tests.

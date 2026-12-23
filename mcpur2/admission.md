# MCPUR2.18 · Guest linking and executable admission

The [BA155 companion profile](ba155.md) documents the shared linker source,
local Anka changes and [FPGA implications](ba155-fpga.md).

On the development board, a cold reset runs AnkaCC-built guest ankald
on MCPUR2. The guest reads two AOM v6 modules with v7 protected frame
metadata, resolves a typed import, verifies the result against the published
file and requests sealing. Init executes from the newly sealed bytes.
The previous [integrated kernel](integrated.md) then handles console I/O,
timer dispatch, child failure, reuse and wait. Init finishes with R0 = 42.

## Reproduce

From anka-cranelift, only the last command needs the sibling Anka checkout.

```sh
cargo build --release --offline --locked --manifest-path mcpur2/Cargo.toml
mcpur2/target/release/mcpur2 --rom --console --budget 200000 \
  --admit mcpur2/evidence/admit.disk mcpur2/evidence/admit.rom 2> /tmp/admit.trace
cargo test --offline --locked --manifest-path mcpur2/Cargo.toml --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B mcpur2/check-admission.py
```

The console prints Anka64, I and K on separate lines. The headless trace
records 114,064 reset instructions including 108,420 in the linker.
The following excerpt shows the seal, relocated call and final result.

```text
Reset pc=0x684 physical=0x16684 word=0x84840de8 [0x9de8]=0xa8 -> Reset
User pc=0x44 physical=0x5044 word=0xc8000015 R14=72 -> User
User pc=0x98 physical=0x5098 word=0xb0000001 -> User
User pc=0x9c physical=0x509c word=0x58000001 R0=1 -> User
User pc=0xa0 physical=0x50a0 word=0xb8000000 -> User
User pc=0xa4 physical=0x50a4 word=0xe0000000 -> User
User pc=0x8c physical=0x508c word=0x60280000 R0=42 -> User
User pc=0x90 physical=0x5090 word=0xb8000000 -> User
User pc=0x94 physical=0x5094 word=0xf8000000 -> Halted
```

## Trust and ownership

* The [builder](../examples/link_boot/admission.rs) runs before boot. It
  reuses the integrated init body and replaces its immediate spawn code with
  a call to spawn_code. Anka's reference run provides an expected image.
  The host prepares a dedicated read-only disk and puts an exact copy in
  trusted firmware for comparison. ROM3 v6, device mask 511, carries a
  98,828-byte supervisor with vector 0 and reset 328. Its final 97,148
  bytes are the compiled linker. Only the 16-byte child template remains
  in the old provisioned user payload. No init grant exists at reset.
* Guest startup checks sector 5 first, including generation 1, sizes, entry,
  profile and final commit byte. It verifies every sector using the
  [block controller](storage.md). Sectors 0–1 hold main (848 bytes),
  2–3 hold spawn_code (440 bytes) and 4 holds the 416-byte published file.
  The same buffered bytes checked by the guest supply the link inputs.
* Native guest code builds the control block at virtual 0x20000 and calls
  ankald. It checks status, code length, metadata start, entry, total size
  and every linked word. The published file contains 168 executable bytes
  followed by 248 metadata bytes. Only the first 168 become executable.
* [Hardware](src/boot/entry/admission.rs) supplies fixed, disjoint Fabric
  banks. During linking the input snapshot is read-only. A supervisor
  store to 0x9de8 consumes the private workspace once the call stack has
  unwound. Existing grant commands allocate, seal and map the code.
  Hardware never resolves symbols. The protected CPU profile is restricted
  to this root at PC 0 and a scalar leaf at PC 152. The leaf opens frame
  1, supplies the spawn command, scrubs its local and returns to PC 72.
* [Tests](tests/admission.rs) corrupt both copies for type, frame, entry
  and result checks so initial disk equality alone cannot explain rejection.
  They also exercise stale and short media, denied input writes, skipped
  seal, missing capacity and depleted dispatch allowance.

## Resource policy

Select complete profiles with ANKA_COMPILER_RUN_CONFIG and
ANKA_LINKER_MEMORY_CONFIG **when building the pair**. The Anka bootstrap
and reference link validate the selected files. The builder records the
application settings in the pinned directory. Standalone execution requires
no host configuration lookup. To regenerate into an existing directory use
`cargo run --release --offline --locked --example link_boot -- --admission DIR`.

| Selected input | Default | Use |
| --- | ---: | --- |
| application_output_bytes | 1,048,576 | Guest control offsets 96 and 104 |
| control_work | 10,000,000 | Guest control offset 120 |
| link_dispatches | 4,000,000,000 | Charge before each linker instruction. Single CPU reset has no scheduler quantum. |
| application_stack_bytes | 16,384 | Private stack above 8 KiB control, staging and scratch |
| application_placement_base / bytes | 65,536 / 7,340,032 | Place workspace first, then page-aligned code |
| application_ram_bytes / virtual_bytes | 16,777,216 / 8,388,608 | Reject layouts beyond either extent |

The CLI budget independently caps the whole run. The board reserves a
128 KiB supervisor maximum and up to 64 KiB linker stack. Other profiles
retain their 4 KiB banks. Scratch capacity is three times total input
length, 3,864 bytes in a 4 KiB slot. A larger policy alone cannot resize
this six-sector fixture. The [profile check](check-admission.py) rebuilds
the default pair and boots a second pair with different stack, placement,
output, work and dispatch settings.

## Evidence boundary

This is a bounded SH06 experiment. The host still publishes the disk and
firmware pins one exact release. A trusted supervisor runs the linker.
The board has no installed identity, general frame interpreter, rollback
counter or recovery after consumption. The disk layout is separate from
the two-slot .17 filesystem. Before generalizing, move publication to a
guest writer, bind the launch to its authorized generation and test a
failed rebuild followed by reboot. Older output must remain inadmissible.

| SHA-256 | Artifact |
| --- | --- |
| 41954e9a423f4a55ff2fd857c4f474eddff0d16959d0af4719a10d2d9e4ce511 | admit.disk |
| ff9e9d9bd3e7ed3e66c0b7a1b6b0d624f6ea71c633f76f8aaa952339923d3b95 | admit.rom |

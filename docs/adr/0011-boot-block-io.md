# ADR 0011 · A block port for native guest startup

Accepted for MCPUR2.17 development boots.

## Decision

Use a synchronous programmed I/O port during supervisor startup. A guest
driver issues every read and write. The emulator supplies only an opaque
sector device. Directory parsing, version selection, comparison, installation
and recovery execute as Anka64 instructions.

Anka's [reference block controller](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/src/anka64/block.rs)
has two asynchronous request slots with Fabric-mediated DMA. Its storage
write helper is for setup. We need a writable path before we have guest
DMA delegation, completion processing and teardown. This experimental
port uses no DMA. It exercises neither pin retirement nor the reference
controller's asynchronous protocol. Keep the reference controller and
its Kleis obligations for the later device port.

**Fabric is hardware.** It still enforces instruction fetch and memory
access. The CPU decodes supervisor MMIO. The block device receives
sector numbers and bytes, with no guest RAM address or file authority.
Rust implements the emulated device. On an FPGA, the same registers can
front a storage controller. The guest kernel owns the driver in both cases.

## Machine interface

ROM3 table version 5, device mask 255, reset PC 328, vector 0, init PC 4.
The development board requires an explicitly attached medium. Version 4
rejects a storage image. The initial read-only image appends six 512-byte
sectors after the child template. Expose those bytes through the table
window at 0x91b0–0x9daf. Only the guest knows their contents.

| Address | Operation |
| --- | --- |
| 0x9dd0 | Read capacity in 512-byte sectors |
| 0x9dd8 | Write twice the LBA for a read, twice the LBA plus one for a write |
| 0x9de0 | Read the byte count, or all ones for an invalid block or device error |
| 0x9e00–0x9fff | Transfer 64 aligned little-endian words to or from a staging buffer |

A command completes before the next instruction. A failed or short
read clears the whole staging buffer. The guest checks for exactly
512 before consuming it. A short write can change a prefix. The file
backend synchronizes data before acknowledging success. On an error
the guest must assume the write could have reached the medium.

The controller grant lasts through startup only. After launch the
service and user paths have no block port. A persistent runtime driver
needs explicit per-request authority and serialization. The current
CLI uses one exclusive writer by convention. Concurrent attachment,
physical sector tearing out of order and device-cache behavior after
power loss remain outside this test.

## Publication

The [guest driver](../../examples/link_boot/storage.rs) uses two fixed
slots. Write and verify both data sectors first. Write the directory
last, with a commit byte in its final position. A prefix write to a
fresh directory leaves this byte zero. Compare every word of committed
metadata before using the two embedded LBAs. Then compare each file,
including padding, with the selected ROM reference. Only a fully
matching pair permits startup to continue.

The expected version comes from the chosen development ROM. A mount
cannot authorize code execution. A newer image, a trusted installation
record and protected executable admission are distinct requirements.
A replacement of both the ROM and its disk is outside this experiment.
See the [boot evidence](../../mcpur2/storage.md).

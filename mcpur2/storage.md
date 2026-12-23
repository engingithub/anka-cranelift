# MCPUR2.17 · Persistent guest files across cold reset

A native Anka64 startup driver installs and verifies two files in a
fixed directory. A second kernel image upgrades them in a separate
slot. Each invocation starts a fresh emulator with the same raw disk.
Only a successful mount continues into the [integrated kernel](integrated.md).

## Reproduce

Use a new temporary directory. **The disk argument names a writable,
dedicated 3,072-byte image.** The CLI creates the file when missing.
An existing file of this size may be overwritten by the guest.

```sh
cargo build --offline --locked --release --manifest-path mcpur2/Cargo.toml
work=$(mktemp -d)
for mode in install install upgrade verify; do
  mcpur2/target/release/mcpur2 --rom --console --disk "$work/disk" \
    --budget 6000 "mcpur2/evidence/storage-$mode.rom" 2>>"$work/trace" || exit 1
done
shasum -a 256 "$work/disk"
```

| Boot | Steps to HALT | Guest sector writes in order | UART after banner |
| --- | ---: | --- | --- |
| [Install](evidence/storage-install.rom) | 4,346 | 0, 1, 2 | fs1, I, K |
| Cold remount with install ROM | 2,130 | None | fs1, I, K |
| [Upgrade](evidence/storage-upgrade.rom) | 5,900 | 3, 4, 5 | fs2, I, K |
| [Verify](evidence/storage-verify.rom) | 2,114 | None | fs2, I, K |

The ready-sink runs all finish at R0 = 42. The final disk SHA-256 is
`a4f74d6126aeec9c191216d2d5fefecfa2cdc029da8ebd3a0e35a619c45f6dbd`.
The [isolated runner](check-cpu.py) performs the four boots without
Anka, the guest compiler or any hosted OS services.

## What is on the disk?

[Anka's string library](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/userspace/lib/string.c)
supplies the actual C input. The [builder](../examples/link_boot/storage.rs)
uses AnkaCC2 and guest ankald to prepare the source and linked text in
the ROM. The driver creates the disk files from these bytes. Compilation
is still host-orchestrated.

| Directory version | Function | src/lib.c | bin/lib | Directory sector |
| --- | --- | ---: | ---: | ---: |
| 1 | anka_sorder | 77 bytes | 304 bytes | 2 |
| 2 | anka_sfold | 82 bytes | 292 bytes | 5 |

The directory contains the signature ANKAFS01, version, entry count,
linked entry offset, two fixed path records and a final commit byte.
Each record carries a 16-byte name, LBA and length. These two paths
are fixed records. There is no general path resolver yet. The guest
checks the directory before following either LBA. The [controller](src/boot/entry/block.rs)
knows only block geometry and completion status.

On a short upgrade write, a cold install boot can still read version 1.
Retrying upgrade rebuilds the unpublished slot. When version 2 commits,
the old ROM refuses to mount version 1. The verify ROM always requires
version 2 and never issues a write. See [ADR 0011](../docs/adr/0011-boot-block-io.md)
for the assumptions on ordered writes and the hardware boundary.

## String instructions and stdio

The [Anka64 ISA](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/src/anka64/desc.rs)
defines byte loads and stores (LDB, STB) and protected pointer operations
(PADD, PREAD, PWRITE). It has no dedicated strlen, string copy, string
scan or memcmp opcode. MCPUR2 currently implements a subset of this ISA.
The boot driver transfers aligned words through LD and ST.

TC134 already implements string algorithms in guest C. Reuse those
routines above the driver. Their [protected helpers](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/src/anka64/os/strings.rs)
use SYS_BYTE_CHECK (30) for spans and bytes, SYS_BYTE_PAIR (31) for
overlap and SYS_STRING_STATE (32) for the per-context tokenizer cursor.
The two scalar functions selected for storage avoid those dependencies.

TC145 [stdio](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/userspace/lib/stdio.c)
already supplies FILE, buffering, fread, fwrite and flushing. Its stream
references and I/O use SYS_STDIO_REF (36) and SYS_STDIO_IO (37). Native
integration needs the protected handle and scope checks of TC139/GF130
inside the kernel, plus guest heap and stream state. A block number
cannot stand in for a file handle. No libc algorithm belongs in the
emulator.

## Verification and limits

```sh
cargo test --offline --locked --manifest-path mcpur2/Cargo.toml --all-targets
python3 -B mcpur2/check-cpu.py
cargo run --release --offline --locked --example link_boot -- --storage
```

The last command needs sibling Anka revision e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13.
It rebuilds and compares all three images. They retain the [MCPUR2.16](integrated.md)
vector, Rust quota policy and init. Supervisor text sizes are 1,456,
1,640 and 1,056 bytes respectively. The extra archive is read-only.

[Fault tests](tests/storage.rs) cover undersized media, storage full,
short transfers, bad lengths, changed source and code, stale directories
and reset on either side of each durable upgrade write. The controller
tests reject invalid registers and out-of-bounds block numbers.

This is bounded development storage. It does not establish general
filesystem support, runtime stdio, installed-boot authority or hardware
power-loss guarantees. The [next milestone](os-boot-plan.md) must verify
object metadata, link, seal and admit code in the guest. Stored text
is data until then.

### Does strlen run in the kernel?

AnkaCC compiles the library's C loops into guest instructions. For example,
`strlen` checks the initial span, advances a protected pointer and tests
each byte until it sees zero. Its helper `anka_sread(p)` invokes
`anka_byte_check(p, 1, 2)`. The current compiler implements this intrinsic
through syscall 30. That means a trap for each byte read, including the
terminator. The [kernel handler](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/src/anka64/os/strings.rs)
authenticates the saved pointer and performs the protected access.
The guest loop decides when to stop. Similarly, `memcmp` compares bytes
and chooses its result in guest code. Neither operation needs a dedicated
OS call.

Preserve the [current ABI](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/docs/STRINGS_RUNTIME.md#byte-services-and-lifetime)
when porting existing binaries. Separately evaluate lowering eligible
byte operations to PREAD and PWRITE. Require equivalence for rights,
bounds, revocation, protected cells and fault behavior before removing
any trap. The CPU and hardware Fabric must enforce protection on every
access. A one-time span check alone cannot authorize future accesses.

# MCPUR2.10 · Preempting two isolated processes

Both programs start at PC 4 with SP 0x2000. Each writes to SP − 8.
If the switch leaves the wrong stack active, A can read B's 99.
The [43-instruction trace](evidence/processes.txt) shows A recovering
40 and adding 2 to halt with R0 equal to 42.

| Process | Domain | First fetch | Physical backing of virtual 0x1ff8 | Stored value | Saved PC |
| --- | --- | --- | --- | --- | --- |
| A | 2 | 0x5004 | 0x7ff8 | 40 | 0x0c |
| B | 3 | 0xa004 | 0xcff8 | 99 | 0x10 |

The supervisor starts at PC 52 and handles both timer events at vector
0. Its [linked handler](../examples/link_boot.rs) requests each exchange
before ERET. The [board](src/boot/entry/process.rs) enforces the owner
and grant checks in [ADR 0004](../docs/adr/0004-process-isolation.md).

## Reproduce from the repository root

The first three commands use the checked-in ROM and standalone emulator.
The last two require the sibling Anka build dependencies.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline -- --rom mcpur2/evidence/processes.rom --budget 43
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
cargo run --release --offline --locked --example link_boot -- --processes /tmp/mcpur2-processes.rom
cmp /tmp/mcpur2-processes.rom mcpur2/evidence/processes.rom
```

The 188-byte [ROM](evidence/processes.rom) uses MCP2ROM2. Its 48-byte
header extends the ROM1 fields with a little-endian u64 peer text size
at offset 40. Kernel, A and B occupy 96, 24 and 20 bytes in that order.
The loader checks each length and the exact total. Reset validates the
peer entry against B's own text.

## Failure cases and scope

[![SH04 return failure path in the Kleis Graph Editor](../docs/images/trap-return-quarantine.png)](../docs/Trap-return.md)

SH04 illustrates the earlier single-return failure path. Evidence for
two processes comes from the [integration tests](tests/processes.rs)
and [internal fault injections](src/boot/entry/process.rs). They cover
foreign saved state, stale events, substituted banks, invalid grants,
out-of-window accesses and malformed images. The isolated checker also
removes six process checks individually and requires the corresponding
test to fail. A budget of 42 must expire before HALT.

User data operations here are aligned scalar loads and stores in a
private 4 KiB stack window. This run covers two fixed processes on one
CPU. It leaves pointer tags, dynamic mappings, multicore publication
and a full guest OS boot open.

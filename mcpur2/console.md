# MCPUR2.11 · Console output from reset

Run from the repository root. The checked-in ROM needs only the
standalone Rust crate.

```sh
cargo run --quiet --offline --locked --manifest-path mcpur2/Cargo.toml -- \
  --rom --console mcpur2/evidence/console.rom --budget 119 2> /tmp/mcpur2-trace.txt
```

The [20 bytes on stdout](evidence/console.out) come from guest stores.

```text
Anka64 dev v1
timer
```

The [trace](evidence/console.txt) identifies each write by issuing PC,
physical instruction address, domain and value. Without --console the
CLI retains the earlier trace-only stdout interface. With --console it
writes raw bytes to stdout and the trace to stderr.

## What executed

| Retired instructions | Effect |
| --- | --- |
| 1–80 | Supervisor reset at PC 0x98 polls READY before each byte, prints the first line, arms one tick and launches the user at PC 4. |
| 81 | User MOVI sets R0 to 42. The timer expires. Delivery saves PC 8 without retiring an instruction. |
| 82–118 | The vector at PC 0 saves SP. Guest code checks cause 256, polls and transmits the second line, then executes ERET. |
| 119 | User HALT at PC 8. The timer preserved R0 despite the handler using it to transmit bytes. |

[ADR 0005](../docs/adr/0005-console.md) specifies the provisional ports.
[Reset](src/boot/entry/rom.rs) and service use common CMPI and branch
semantics. The [FIFO](src/boot/entry/uart.rs) persists across launch
and return. Library clients can supply a nonblocking sink through
`enter_with_sink`, then call `drain_tx` once after each successful
`step`. Returning false retains the oldest byte. The CLI uses synchronous
host writes. An instruction budget bounds guest polling, not time spent
inside a blocking host I/O call.

## Verification

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
# Optional build-time comparison with the sibling Anka tree
cargo run --release --locked --offline --example link_boot -- --console
```

The [builder](../examples/link_boot.rs) links AOM v6 with ankald.
The [524-byte ROM](evidence/console.rom) contains a 40-byte ROM1 header,
472 bytes of supervisor code and 12 bytes of user text. Its SHA-256 is
`f2a7c6ec664125d9f635a04ca3a0597df6b0ee2583d722009c8605b81cb5558b`.

The [tests](tests/console.rs) change a guest immediate to alter one byte,
stall and resume the sink, force an illegal fifth write, check reset and
reject unauthorized or malformed accesses. The isolated checker compares
both streams at 119 instructions, expects budget exhaustion at 118 and
checks the first byte and its trace at six. Four mutations exercise
capacity, byte range, order and retention on refusal.

This development ROM has transmit only. It supplies no terminal input,
SYS_WRITE service, login or installed boot authorization. See the
[authority requirements](os-boot-plan.md#boot-authority--required-for-an-installed-system).

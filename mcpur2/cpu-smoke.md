# MCPUR2.02 · First standalone instruction run

The [CPU](src/cpu.rs) executed three Anka64 instructions through the Rust
Fabric and halted at byte offset 8 with R0 equal to 42. The [host executable](src/main.rs)
can also load raw guest bytes. The emulator needs no sibling checkout,
guest compiler or hosted Anka service.

## Reproduce from the repository root

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --quiet
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
```

## Instruction trace

The fixture is hand encoded against Anka revision `10fc2d4`. See the
[descriptors](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/desc.rs),
[encoding](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/isa.rs)
and [HALT handling](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/core.rs#L1474-L1480).
Start at PC zero with 32-bit little-endian instruction words.

| PC | Word | Instruction |
| ---: | --- | --- |
| 0 | `0x58000028` | `movi r0, 40` |
| 4 | `0x40000002` | `addi r0, r0, 2` |
| 8 | `0xf8000000` | `halt` |

The [recorded output](evidence/cpu-smoke.txt) lists committed instructions.
Each fetch number identifies a Fabric transaction. Physical addresses are
diagnostic output only.

```text
fetch=1 pc=0x0000 physical=0x1000 word=0x58000028 R0=40
fetch=2 pc=0x0004 physical=0x1004 word=0x40000002 R0=42
fetch=3 pc=0x0008 physical=0x1008 word=0xf8000000
stop=Halted steps=3 PC=8 R0=42 Z=0 N=0 C=0 V=0
```

## Execution rules

The loader provisions one sealed object of 1 to 4096 bytes at fixed
placement. CPU and DMA stores to code are denied. Each aligned fetch
uses the CPU port with execute access, the bound generation and the
four-byte range starting at PC. Fabric retires the fetch before decode.
A partial trailing word faults if reached. An unsupported word leaves
PC at that instruction and produces no committed step.

The CPU starts with 16 zeroed 64-bit registers and clear flags. The top
six bits select the opcode. MOVI (0x16) and ADDI (0x10) take destination
bits 25..22 and a signed 18-bit immediate. ADDI reads bits 21..18 as
the source register, wraps at 64 bits and updates zero, negative, carry
and signed overflow. MOVI preserves flags. Both advance PC by four.
HALT (0x3e) preserves PC and flags and prevents subsequent fetches.

Append `-- --budget 2` to the run command to stop just before HALT,
or `-- image.bin` to supply a flat little-endian image. The default
budget is 1024 instructions. The executable exits with 0 for HALT,
1 for a CPU fault or unsupported word, 2 for input errors and 3 for
budget exhaustion. Exhaustion occurs before the next fetch.

## Evidence and limits

[Eight integration tests](tests/cpu.rs) cover provisioning, execution,
flags, precise faults, retirement and the command line. The [isolated
check](check-cpu.py) builds a release executable offline with a fresh
Cargo home and target directory. It compares the complete trace, then
runs a separate image computing R0 = R1 + (-7) from R1 = 100 and checks
four failure cases. Six temporary mutations check fetch permissions,
endianness, sign extension, HALT, budget enforcement and carry.

[MCPUR2.03](differential.md) compares this profile against unmodified MCPUR.
This run establishes only the three-instruction profile. AOM loading,
supervisor boot, TRAP, ERET and guest OS services remain outside it.

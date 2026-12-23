# MCPUR2.13 · Cold boot through guest startup

The [linked image](evidence/handoff.rom) boots from a versioned physical
map, initializes a writable section, installs a supervisor vector and
starts a minimal user program. Its first timer interrupt changes a value
that the next syscall reads. [ADR 0007](../docs/adr/0007-development-handoff.md)
specifies the board ABI and the separate installed-boot requirements.

## What boots what?

The [first linked ROM](linked-boot.md) appeared in MCPUR2.07.
MCPUR2.13 makes the handoff between the board and startup code explicit.
These names describe different parts of the same boot.

| Part | Role in this development machine |
| --- | --- |
| ROM image | A file containing the handoff table, linked supervisor text and linked init text. ROM is the board's read-only input format. A physical ROM chip is optional. |
| Board loader | [Rust device code](src/boot/entry/handoff.rs) checks the selected profile and image geometry, provisions sealed banks, and starts the CPU at the reset PC. This runs before any Anka64 instruction. |
| Firmware | The first Anka64 instructions at reset. Firmware shares the supervisor image with kernel startup. It reads the board description and prepares writable memory, SP and the vector. |
| Kernel and init | Supervisor code launches init. Init runs in user mode and invokes the resident kernel through TRAP. |

The current loader and firmware together perform a small bootstrap.
The build has already linked the kernel and init. There is no separate
guest bootloader that selects an installed kernel from storage, authenticates
it, loads it and recovers a previous installation. That work depends on
the [installed boot authority contract](../docs/adr/0007-development-handoff.md#installed-boot-boundary)
and the storage and admission milestones. Keycloak enters the enrollment
flow, before ordinary machine boot authorization.

[![Kleis Graph Editor showing the SH03 vector and supervisor stack checks](../docs/images/trap-entry.png)](../docs/Trap-entry.md)

The SH03 screenshot shows why startup must prepare a valid vector and
stack before the first interrupt. The execution trace below records the
actual ROM3 boot. The graph covers event entry only.

## Reproduce

From the repository root, run the standalone emulator with explicit test
authority. The final command also requires the sibling Anka checkout.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline -- --rom --dev-board mcpur2/evidence/handoff.rom --budget 73
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
cargo run --release --locked --offline --example link_boot -- --handoff
```

The [builder](../examples/link_boot.rs) uses ankald to resolve the AOM v6
startup, vector and init symbols. It compares the rebuilt ROM byte for byte with the 384-byte
fixture. The fixture has SHA-256 `995fcd433255e767c84658ace3f212d94a6b521ab88deb0590c28ec893b0e233`.

## Read the trace

| Guest instructions | Result in the [recorded trace](evidence/handoff.txt) |
| --- | --- |
| 1–48 | Startup loads SP from the table, copies 41 and 0x1234, zeroes four BSS words and installs the vector. It arms a one-tick timer and enters init at PC 4. |
| 49 | Init writes zero to R0. The next boundary delivers a timer with resume PC 8. Delivery consumes no guest instruction. |
| 50–59 | The guest handler sees cause 256, increments the counter at 0xa010 and executes ERET. |
| 60–72 | Init issues TRAP 7. The same vector sees cause 7, adds the counter to the first data word and returns 42. |
| 73 | Init halts at PC 12. |

The [cold-boot tests](tests/handoff.rs) compare all 73 retired steps from
two different kernel data/BSS fills, 0xa5 and 0x5a. The backing is dirty
before startup. The stack banks retain their existing clean provisioning.
Changing the first initializer to 70 gives 71. Delaying the timer gives
41. These controls distinguish actual memory and event effects from a
fixed return value.

Malformed or overlapping maps, stale grants, wrong entry points, missing
section writes, early timer arming, repeated vector installation and user
access to privileged memory are rejected. The [internal test](src/boot/entry/handoff.rs)
also withdraws a data or stack grant before launch. The isolated checker
requires budget exhaustion at 72 and detects nine handoff mutations.

This is a hand-assembled development boot. The init fixture makes one
syscall and halts. Fabric allocation, a guest process manager, native
enrollment and a self-rebuilding Rust OS remain future work.

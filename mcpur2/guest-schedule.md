# MCPUR2.15 · Init survives a child fault and reuses its slot

Two linked ROMs differ by one byte in the guest scheduler. Both start
with init alone, execute two distinct children in the same physical
window and return **42**. [ADR 0009](../docs/adr/0009-guest-scheduling.md)
describes the two-slot hardware contract.

| Guest policy | Instruction steps | Timer deliveries | Context switches | Trace |
| --- | ---: | ---: | ---: | --- |
| Arm the timer and dequeue on interrupt | 226 | 2 | 4 | [schedule](evidence/schedule.txt) |
| Dequeue in the spawn handler | 206 | 0 | 4 | [immediate](evidence/immediate.txt) |

## Reading the timer trace

1. Firmware prepares init through the [Fabric grant](guest-fabric.md).
   Init opens its protected frame and issues TRAP 7. The kernel writes
   0x101 to the process port, queues 0x102 and arms the timer.
2. The interrupt handler consumes the queued command. ERET switches
   from slot 0 to slot 1. The first child attempts privileged ERET at
   physical 0xc000. The guest handles the fault, records 2 and requests
   stop with 0x105. Hardware validates the return to init.
3. Init waits. The handler reaps with 0x104 and returns 2. Init stores
   this value in a protected local. The guest creates a new child with
   0x203 and dispatches with 0x202. The new context starts at 0xc004.
4. The second child exits through TRAP 7 with 40. Commands 0x205 and
   0x204 stop and reap it. Init reads the original 2 through its surviving
   pointer, adds 40, clears the frame and halts. The queue is empty.

The [integration tests](tests/guest_schedule.rs) also change the exit
value to 1, the same number as a spawn request. Init then returns 3.
The protected caller slot determines how the guest interprets the value.

## Reproduce from the repository root

The linked images and standalone emulator need no Anka checkout at runtime.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked -- --rom --schedule-board mcpur2/evidence/schedule.rom --budget 226
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked -- --rom --schedule-board mcpur2/evidence/immediate.rom --budget 206
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B mcpur2/check-replay.py
```

With the sibling Anka and Kleis projects available, compare the AOM
builds against both checked-in images and run the model checks.

```sh
cargo run --release --offline --locked --example link_boot -- --schedule
cargo run --release --offline --locked --example link_boot -- --immediate
python3 -B scripts/check-guest-schedule.py
```

## Verification boundary

The [Kleis model](../theories/guest_schedule.kleis) checks seven properties
of the free, runnable, running and stopped states. Four
[unsafe claims](../theories/guest_schedule_false_witnesses.kleis) have
counterexamples. Progress requires a valid destination, a guest issuing
the next command, quiet banks and an available generation.

The [process tests](src/boot/entry/process.rs) inject stale commands,
delayed CPU and DMA replies, damaged parent mappings and loss of authority
at publication. Eight deliberate scheduler mutations must be detected.
The model abstracts away instruction decoding and guest RAM. These checks
do not prove general scheduler liveness or full kernel correctness.

[MCPUR2.16](os-boot-plan.md) combines this lifecycle with console I/O
and a compiled Rust policy in one kernel.

## What happens if the return to init fails?

| Validated return | Lost authority |
| --- | --- |
| [![SH04 return to the saved context](../docs/images/trap-return-success.png)](../docs/Trap-return.md) | [![SH04 retaining the saved image in quarantine](../docs/images/trap-return-quarantine.png)](../docs/Trap-return.md) |

These Kleis Graph Editor screenshots show the shared SH04 return rule.
The child fault is recoverable while init's saved context and grants
remain valid. If the return itself fails, MCPUR2.15 retains both
contexts. The lifecycle tests exercise that two-context case.

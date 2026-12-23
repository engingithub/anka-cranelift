# MCPUR2.09 · Guest-directed timer preemption

The [linked ROM](evidence/timer.rom) starts at supervisor PC 52 with a
96-byte kernel and 24 bytes of user text. Both user entry symbols are
resolved by ankald. The [39-instruction trace](evidence/timer.txt) records
two interrupt deliveries and two guest-requested exchanges.

| Step | Guest-visible result |
| --- | --- |
| Slot 0 starts at PC 4 | MOVI sets R0 to 40. The initial one-tick timer expires. |
| Timer event 1 | Save PC 8. Guest code requests a switch and arms two ticks. ERET consumes one tick and enters slot 1 at PC 16. |
| Slot 1 executes | MOVI sets its R0 to 99. The second tick expires. |
| Timer event 2 | Save PC 20. Guest code requests exchange without rearming. ERET resumes slot 0 at PC 8 with the original R0 and SP. |
| Slot 0 resumes | ADDI produces 42 and HALT stops execution. |

[ADR 0003](../docs/adr/0003-interrupt-delivery.md) defines the provisional
board interface and arbitration rules. The [guest handler](../examples/link_boot.rs)
decides whether to switch and rearm. The [interrupt controller](src/boot/entry/interrupts.rs)
does not choose a process. [ERET](src/boot/entry/eret.rs) publishes a
validated exchange and keeps pending sources live.

## Reproduce

```sh
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline -- --rom mcpur2/evidence/timer.rom
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
```

For library users, call `deliver_pending()` before each `step()`, as the
ROM CLI does. Delivery itself consumes no guest instruction. The low-level
step interface remains available for testing exact event boundaries.
The saved header now uses `cause: Cause` in place of `trap: u8`.

With Anka available, rebuild and compare the ROM and run the reference test.

```sh
cargo run --release --offline --locked --example link_boot -- --timer
cargo test --offline --locked --test mcpur_boundary interrupt_schedules_match_reference
```

ROM SHA-256 is `59878ce8ca52244242a6e7c2d256c823219e96dd4e0758ef73e99da1b6070ef5`.

## Evidence and limits

The [reference comparison](../tests/mcpur_boundary.rs) covers all 256
four-round sequences of neither source, timer, device or both. It compares
delivery, cause, pending bits, return PC and restored interrupt enable.
The [ROM tests](tests/timer.rs) carry an unselected device request across
a switch and let the timer expire during its masked handler. Unit tests
cover repeated posts, failed publication, invalid incoming SP, timer
scratch isolation and forbidden argument reads. The isolated checker
matches the trace at a budget of 39, requires exhaustion at 38 and
detects five interrupt mutations.

The two contexts share one user domain and map. The device interrupt is
a synthetic source. Pending requests coalesce per source. This experiment
does not establish multi-process isolation or a bound on scheduling
latency. [MCPUR2.10](processes.md) separates process mappings and binds saved state
to each process's live authority.

## Return validation at the switch

[![Kleis Graph Editor showing the SH04 publication path](../docs/images/trap-return-success.png)](../docs/Trap-return.md)

The SH04 screenshot illustrates validation before publication. The timer
experiment extends that boundary to check the suspended context as well.
The [timer trace](evidence/timer.txt) and [switch tests](tests/timer.rs)
supply the evidence for this extension. The graph models a single return.

# MCPUR2.05 · Atomic TRAP through the first kernel store

The [single-event machine](src/boot/entry.rs) executes a user TRAP,
captures the scalar caller and executes the first supervisor ST through
Fabric. The [guest example](examples/trap.rs) issues TRAP 42 at PC 0
with user SP 0x2000. The handler at kernel PC 4 stores its own SP
0x4000 at 0x3ff8. User PC 4 is the continuation in a different map.
The [recorded trace](evidence/trap.txt) also shows the outcome when the
store targets the exclusive end of the stack.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked --example trap
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --all-targets
python3 -B mcpur2/check-cpu.py
# Additional reference and model checks with the sibling Anka and Kleis installations
python3 -B scripts/check-trap-entry.py
```

[![SH03 entry phases and failure branches in the Kleis Graph Editor](../docs/images/trap-entry.png)](../docs/Trap-entry.md)

The SH03 model separates capture, validation and publication. Exclusive
access during one step keeps these stages private. The published phase
selects the active CPU and its bindings together. No caller-supplied
address is used to locate the kernel vector or stack.

## Observations

- The fixture launcher consumes a validated board. Kernel domain and map
  1 own text and stack at physical bases 0x1000 and 0x3000. User domain
  and map 2 own separate text at 0x5000 and optional stack backing at
  0x7000. The user stack is a preservation witness. User memory
  instructions are outside this profile.
- The saved slot holds all 16 registers, flags, issuing PC and CPU state.
  Private metadata retains the handler descriptor, boot incarnation,
  event ID, caller bindings, prior interrupt enable, TRAP immediate and
  checked PC + 4. One boot incarnation owns one caller. Pending timer
  state stays live across the masked interval.
- The clean kernel CPU takes SP and PC from the descriptor. Its first
  instruction must be ST with SP as base. The CPU decodes the source
  and signed displacement, checks arithmetic and alignment, and submits
  an eight-byte write against the stack generation. PC advances only
  after Fabric commits. Service is the observation point after that store.
- The [reference assembler probe](../tests/trap_entry.rs) supplies the
  SH03 TRAP, HALT, ST and ERET words. Both mapped and absent caller
  stacks reach the same kernel store. The legacy probe writes into the
  caller stack or faults if it is absent. The standalone run stops before
  ERET. A separate test uses identical user and kernel SP values.

## Containment

[![SH03 quarantine with the saved caller still protected](../docs/images/trap-entry-quarantine.png)](../docs/Trap-entry.md)

| Failure | Observable outcome |
| --- | --- |
| Busy slot, exhausted event ID or failed capture | No new caller image. Any previous owner survives. |
| Invalid or changed bank, outstanding operation | Complete image retained. Supervisor issue stays closed. |
| Revoked fetch, unexpected handler, revoked or invalid stack access | Withdraw the active selector, retain the image and leave memory unchanged. |

Repeated steps after quarantine return the same reason without retry.
The isolated checker detects seven entry mutations including wrong SP,
wrong continuation, missing revalidation and release from quarantine.
The SH03 formal checks apply to the model. Rust tests exercise selected
executions and injected failures, without proving general refinement.

The host still provisions one user fixture with interrupts initially
enabled. No scheduler, nested events, pointer authority, concurrent bus
masters, emergency recovery or guest boot sequence is modeled here.
[MCPUR2.06](eret.md) validates the saved caller, continuation and return
authority before consuming this slot or publishing the user bank.

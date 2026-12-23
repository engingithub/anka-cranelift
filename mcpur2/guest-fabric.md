# MCPUR2.14 · Hardware Fabric grants and protected init

The [development firmware](handoff.md) can now retire one allocation and
launch init from its successor. The [board contract](../docs/adr/0008-guest-fabric.md)
keeps the physical extents fixed. Guest code controls their lifetime.

## Reproduce from the repository root

```sh
python3 -B scripts/check-guest-fabric.py
cargo run --release --offline --locked --example link_boot -- --fabric
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked -- --rom --fabric-board mcpur2/evidence/fabric.rom --budget 99
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B mcpur2/check-replay.py
```

The [builder](../examples/link_boot.rs) assembles Anka64 code and compares
the linked result with the [488-byte ROM](evidence/fabric.rom). Its 176-byte
table precedes 256 bytes of supervisor code and 56 bytes of init code.

## Reading the [execution trace](evidence/fabric.txt)

1. Reset starts at 0x44. The guest sends 0x101 through 0x105 to allocate,
   seal, map, revoke and release generation 1. Commands 0x201 through
   0x203 prepare generation 2. Skipping the mapping prevents launch.
2. Init opens its frame. A timer interrupts it and the supervisor counts
   one tick. Init writes 40 through R2, spills that pointer through R4
   and clears R2 before TRAP 7.
3. The handler returns the initialized data value 1 plus one tick.
   After ERET, R4 still identifies the spill cell. PLOAD at 0x24
   restores R2. PREAD obtains 40 and ADDV produces **42**. Init closes
   the frame and halts after 99 instructions and one interrupt delivery.

The trace prints only the first word of a pointer store. The
[integration tests](tests/guest_fabric.rs) inspect the saved and active
register tags, return value and scrubbed stack. Unit tests also damage
individual tags and payload words, change generations at return, hold
pins on either bank and replay delayed completions.

## Evidence and limits

The [Kleis model](../theories/guest_fabric.kleis) combines trap return
and migration predicates with the bounded grant lifecycle. Ten checks
pass and six [unsafe claims](../theories/guest_fabric_false_witnesses.kleis)
have counterexamples. The positive path requires pins to drain.
A permanently stalled device can still prevent reuse.

The CPU mutation suite detects ten deliberate changes to this profile.
These checks exercise a single pair and a fixed root frame. They do
not establish equivalence with Anka's general frame loader or prove
the Rust implementation refines the model. [MCPUR2.15](os-boot-plan.md)
must address scheduling and recovery after a caller loses its mapping.

## Why revocation blocks return

[![Kleis Graph Editor showing the quarantined image in SH04](../docs/images/trap-return-quarantine.png)](../docs/Trap-return.md)

The [SH04 return model](../docs/Trap-return.md) keeps the protected
image when return validation fails. MCPUR2.14 exercises this outcome
by revoking the live mapping during service. The screenshot illustrates
the shared return rule. The Rust tests exercise the new Fabric command.

# MCPUR2.03 · Comparing the first Anka64 instructions

MCPUR and MCPUR-2 agreed at **4,623 instruction boundaries across 1,543
fixtures** for the MOVI, ADDI and HALT profile, including failed fetches
and an illegal word. A separate ADD control produced the expected
difference. Neither CPU implementation changed for this comparison.

## Reproduce

From the repository root with the sibling Anka checkout and cached dependencies,
run

```sh
python3 -B mcpur2/audit.py
cargo test --locked --offline --test mcpur_differential
cargo test --locked --offline --test mcpur_boundary --test trap_entry --test trap_return
python3 -B mcpur2/check-cpu.py
```

The [root integration test](../tests/mcpur_differential.rs) uses Anka
[10fc2d4](https://github.com/engingithub/anka/tree/10fc2d49808b5d142134bf22d43bb9dcfabef5ef)
and MCPUR-2 at `de2e58f`. The MCPUR2.01 audit found no drift in its
reviewed paths. Only the root package adds a development dependency.
The last command builds the standalone CPU with no sibling checkout.

## How the comparison works

Both machines receive identical bytes, starting PC, 16 register values
and clear flags. The harness calls the reference core's step function
and gives MCPUR-2 a one-instruction budget. Budget exhaustion after a
committed step corresponds to Continue. Physical addresses and internal
ticket numbers are local to each machine.

At each boundary the harness checks the PC, every register, Z/N/C/V,
termination or fault, and preservation of the guest image. It also
checks that MCPUR-2 retires the fetch and preserves both backing images,
and that MCPUR stays in user mode without pending interrupts or event
frames. The [recorded trace](evidence/differential.txt) is checked on
every run. It shows R0 for brevity.

| Group | Fixtures | Boundaries | Coverage |
| --- | ---: | ---: | --- |
| Register matrix | 1,536 | 4,608 | 16 destinations × 16 sources × six operand pairs, each running ADDI, MOVI and HALT |
| Entry and termination | 2 | 5 | Smoke run and entry at the second word |
| Failed fetch or decode | 5 | 10 | Data object, misalignment, fallthrough, partial word and illegal opcode |

The matrix includes register aliasing, both signed immediate extremes,
zero, carry and signed overflow in both directions. MOVI overwrites the
source after ADDI. Checking each step catches differences that this
overwrite might otherwise hide.

## What the fault records mean

[![Kleis Graph Editor showing the TRAP entry stages and failure paths](../docs/images/trap-entry.png)](../docs/Trap-entry.md)

The SH03 model shows where caller state must be saved before the bank
switch. The Rust probes below measure fault attribution directly.

- A read-only data object at PC 4 produces WrongPermission and Denied.
  [Reference Fabric](https://github.com/engingithub/anka/blob/10fc2d4/src/anka64/fabric.rs#L1326-L1340)
  records the object and offset with an empty PC field. The test checks
  those fields separately from the unchanged architectural PC. Future
  trap entry must capture the issuing CPU's PC. A separate [TRAP probe](../docs/Trap-entry.md#capture-the-issuing-pc-before-switching-maps)
  confirms PC 0x8004 and offset 4 under a nonzero mapping.
- Misalignment agrees before memory access. A missing or partial word
  produces TranslationFault on the reference and Range on MCPUR-2.
  The harness groups these as Outside for this single zero-based mapping.
- The reference classifies word 1 as illegal. MCPUR-2 reports the exact
  unsupported word. Only reference-confirmed illegal words share that
  classification. As a negative control, register ADD runs on MCPUR and
  stops as unsupported on MCPUR-2. The test requires that specific mismatch.

This establishes agreement on the tested scalar observations. There are
no guest stores, interrupts, TRAP or ERET in this profile. The reference
trap probes characterize existing behavior separately. [MCPUR2.04](supervisor-reset.md)
establishes the supervisor reset context and validates boot bindings.

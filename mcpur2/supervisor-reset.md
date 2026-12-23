# MCPUR2.04 · Supervisor cold reset

The independent [board model](src/boot.rs) validates a single supervisor
bank before publishing a runnable machine. The [captured run](evidence/supervisor-reset.txt)
starts with interrupts masked, fetches three instructions through Fabric
and halts at PC 8 with R0 equal to 42.

```sh
cd mcpur2
cargo run --locked --offline -- --supervisor
cargo test --locked --offline --all-targets
python3 -B check-cpu.py
python3 -B check-replay.py
```

Append a raw image path after `--supervisor` to supply whole little-endian
words. The scalar comparison mode remains the default. Neither mode
dispatches system calls to a host implementation.

## Reset contract

| Resource | Fixed board profile |
| --- | --- |
| Identity | Descriptor v1, one kernel domain, map and CPU agent, each ID 1 in its own namespace. Firmware supplies a nonzero incarnation. |
| Text | Object 1, sealed RX, 4 to 4096 bytes at virtual zero. Physical base 0x1000, spare 0x2000. Reset and trap vectors default to zero and must each select a complete aligned word. |
| Stack | Object 2, private zeroed RW/NX, no pointer tags. Virtual and physical base 0x3000, spare 0x4000. R15 starts at the exclusive end 0x4000. A custom SP must be eight-byte aligned with room for a descending word. |
| State | Supervisor type owns the bank. R0–R14 and Z/N/C/V start clear, interrupts masked, one empty scalar save slot outside guest memory. |

Provisioning fixes permissions and backing. Reset consumes the board and
checks identities, live object generations, permissions, vector ranges,
SP and slot availability. A failed reset returns an error without a CPU.
A successful run can only fetch from its own bank. No user admission or
guest path to replace the descriptor exists. The IDs select this single
fixed configuration. Multiple domains and a mutable map registry are
outside this profile. The CLI starts a fresh process at incarnation 1.
A persistent reset controller must supply fresh incarnations across reuse.

## Evidence and limits

The reset tests exercise a nonzero entry, distinct vector, minimum SP,
the final aligned vector, stale and substituted bindings, invalid images,
revocation, permission changes, overflowing addresses and missing or busy
storage. A hardware test writes eight bytes through Fabric at SP − 8
(0x3ff8), checks text preservation, rejects stack fetch and text writes,
then runs the original program. The [isolated checker](check-cpu.py)
compares both CLI traces and detects six reset and six scalar mutations.

The reserved slot holds scalar CPU state only. Vector checks establish
fetchability, without proving that a handler is valid. [MCPUR2.05](trap.md) exercises the next step. It must
capture the [issuing PC](../docs/Trap-entry.md#capture-the-issuing-pc-before-switching-maps),
save the caller, switch banks atomically and execute the first store
as a guest instruction. The [SH02 boot obligations](../docs/Kernel-authority.md#what-boot-and-the-machine-must-provide)
also cover future DMA, dynamic allocation, revocation and nesting.

## Where the reset bank is used

[![Kleis Graph Editor showing caller capture, bank validation, vector fetch and stack access](../docs/images/trap-entry.png)](../docs/Trap-entry.md)

The SH03 model shows the later entry sequence that depends on these boot
resources. At reset we establish the bank used by the check, fetch and
stack transitions. The [reset trace](evidence/supervisor-reset.txt)
records the actual CPU run.

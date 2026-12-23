# BA155 implications for an Anka64 FPGA

**The opcode stays the same. The instruction's protection contract now
depends on authenticated attributes of the executing code object.**
An ordinary byte PWRITE may truncate its source. A BA155 store of 256
must fail without changing data or pointer tags. An opcode-only decoder
cannot distinguish these operations.

This is an implementation proposal. The [MCPUR2 trace](ba155.md) is
the initial reference vector. No RTL, timing or area results are claimed.

## Proposed division of work

| Owner | Responsibility |
| --- | --- |
| Guest compiler and ankald | Emit and validate TC144 site kinds 2 and 3. Preserve site PCs relative to their module. |
| Native privileged loader | Validate sealed inputs, perform checked module-base addition, reject duplicate, misaligned and out-of-frame sites, verify opcode and ABI, construct an immutable attribute map. |
| Hardware Fabric | Bind code and attributes to one protected executable identity. Control publication, revocation and migration. Serialize tag, ownership, access and byte commit against competing operations. |
| CPU fetch and decode | Fetch the attribute with the correct instruction and identity. Verify the exact word and scalar operands. Carry the checked access class to the Fabric. |
| Native kernel | Implement the existing TC134 fallback service and deliver precise faults. Supply heap and union policy through protected state or restrict admission to supported objects. |

The loader can translate variable-length records once. The FPGA need not
parse AOM or walk a type graph in the instruction pipeline. Only trusted
publication can install the resulting map. The map restricts access and
never grants a pointer, permission or exemption from bounds checking.

## First board design

Use a two-bit attribute per aligned instruction in block RAM. Encode
ordinary, checked read, checked write and invalid. Keep line validity and
identity separately. A 64-byte instruction line needs 32 attribute bits.
Raw storage is 6.25% of code size, or 64 KiB per MiB of code before
alignment, validity, ECC and identity tags. The witness needs 78 bits for
39 instructions. A later sparse page representation could omit pages
proven entirely ordinary at admission.

1. **Publish together.** Stage code and attributes as non-executable.
   Authenticate the complete publication and atomically expose one sealed
   binding. Deny user and DMA writes to either backing. A machine without
   this feature must refuse marked images or select a separately built
   TC134-only image. It cannot strip the records.
2. **Fetch together.** Match object identity, generation, mapping context
   and instruction offset. A miss stalls or refills. Unknown, inconsistent
   or corrupt metadata faults before issue. Never interpret a missing line
   as an all-ordinary line. Flush both streams on a branch squash.
3. **Check live operands.** Require user execution and the exact decoded
   word. Check the scalar kinds covering R1 and R4, current R2:R3 authority,
   mode 2 with count 1 for reads, or mode 3 with an unsigned value at most
   255 for writes. Do not truncate before checking. Invalid dynamic values
   routed to syscall 30 by the compiler follow that separate path.
4. **Commit once.** A checked Fabric request must resolve current backing,
   domain, owner, bounds, rights and physical or shadow pointer-cell
   overlap, including stale tags. Check heap lifetime and active union
   rules when supported. Hold a pin and serialize conflicting tag or data
   changes through the commit point. A pin alone does not exclude an alias
   writing a pointer tag. Commit union state with a successful write.
   Never expose a speculative read result or clear a tag on rejection.
5. **Retire safely.** Suppress register writeback and memory strobes on a
   refused request. Record the issuing PC and cause. Interrupts must see
   either the whole committed instruction or its pre-instruction state.
   A retried request must not duplicate a completed store.

On revoke, remap or migration, close admission, drain or explicitly cancel
outstanding operations and invalidate cached code and attributes together.
Reject late responses carrying an old identity. Do not recycle the
generation until stale references can no longer match. Context switches
must preserve protected register kinds and restore the executable binding
before resuming. A physical PC alone is unsafe when a bank is reused.

## Verification before enabling general workloads

| Experiment | Required observation |
| --- | --- |
| Replay the compiler fixture | PC 0x40 stores 255, PC 0x84 reads 255, root returns 255 without a user TRAP |
| Same word in an ordinary object | Existing scalar behavior survives, including truncation of 298 to 42 |
| Missing or swapped attribute line, mismatched generation, changed word | No checked request can retire as ordinary |
| Tag inserted by CPU alias or DMA during access | One observable ordering, no protected-byte disclosure, no tag destruction on refusal |
| Revoke or migrate between fetch and commit | Drain or cancel once, no write to reused backing |
| Interrupt and backpressure at each pipeline stage | Precise PC, no partial effect, no repeated write, eventual completion under stated fairness |
| Heap free, union change, stale shadow cell | Match TC134 refusal and commit semantics before admitting those object classes |

Assert that every retired marked operation has a matching sealed lookup
and a successful checked transaction, and every rejected operation leaves
architectural results and storage unchanged. Differentially compare the
retirement trace against Anka and MCPUR2 over their common supported
subset. Separately measure BRAM use, maximum clock, refill stalls and
Fabric contention. Removing per-byte TRAPs alone does not predict speedup.

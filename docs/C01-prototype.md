# C01 — Protected register allocation prototype

**Status** — C01.10 accepted for a restricted Rust experiment. Kleis 1.0.0 passed 54 examples and Z3 explicitly disproved 97 false witnesses. Both acceptance mutations were detected. [Review the decision and limits](#c0110--acceptance-and-handoff).

## Question

Can we represent a protected Anka64 pointer as one indivisible allocation unit and preserve its authority through a move, a forced spill and a reload?

## The smallest useful example

Begin inside an admitted protected frame. A live, non-null pointer in R6:R7 refers to a byte containing 42. The frame has one private pointer spill slot. Keep the pointer live while two other pointers need the two allocatable pairs. Model the resulting spill explicitly.

| Step | Operation | Expected observation |
| --- | --- | --- |
| 1 | Move R6:R7 to R8:R9 with PMOV | The destination carries the same authority and cursor. |
| 2 | Obtain the spill slot address in R10:R11 with PLOCAL, then PSTORE the pointer from R8:R9 | The slot holds both payload words and the protected tag. |
| 3 | Reuse both allocatable pairs for other live values | The original pointer survives only in the spill slot. |
| 4 | After one temporary dies, rematerialize the slot address and PLOAD into the free pair | The restored pointer has the original authority. No live temporary was overwritten. |
| 5 | Read the byte with PREAD into R12 | The result is 42, as in the unspilled reference execution. |
| 6 | Retire the frame and attempt to reuse its local slot authority | Access is rejected. The old frame cannot be used to recover a pointer. |

Repeat with ordinary scalar copies of the two nonzero pointer words. Equal payload bits must never recreate authority. This negative case distinguishes a correct result from an accidental numeric match.

## Prototype allocation policy

| Physical resources | Proposed use |
| --- | --- |
| R0–R5 | Scalar allocation only |
| R6:R7 and R8:R9 | Two indivisible pointer locations |
| R10:R11 | Reserved for protected local addressing |
| R12 | Scalar scratch |
| R13, R14, R15 | Reserved FP, LR and SP |

This partition is local to the example. It deliberately excludes calls and argument shuffling. Anka can use R0:R1 and R2:R3 for pointer arguments. A future call implementation must reconcile those fixed locations with the allocator and its clobber sets.

For the subsequent Rust experiment, evaluate representing each pointer pair by one physical register in an otherwise unused regalloc2 class. Keep both lanes out of every scalar allocation and scratch list. An allocator scratch register used for cycle breaking must never overwrite an address still needed by a spill. If an edit requires unavailable scratch space, reject the plan and record the counterexample.

## C01.2 — Two live pointers

[Compatibility](../theories/live_pairs.kleis) takes two candidate starts and their liveness flags at one program point. Both assignments must be legal. Two distinct live values must occupy different pairs. Once either value dies, the other may reuse its pair. Liveness is supplied by the caller. This step does not compute live ranges or check a sequence of edits.

The quantified noninterference check uses Anka’s `kind107_raw_register` to test each lane of one pair against the other pair’s tag. Two temporary mutations confirmed that the checks reject permitting live aliasing and forbidding reuse.

## C01.3 — Register pressure

[The placement model](../theories/register_pressure.kleis) assumes three distinct live values at one program point. Residency is separate from liveness. A value outside the register file stays live, and its former register index no longer constrains the assignment.

Z3 ruled out all three values being resident for every triple of 64-bit starts. Any one value can leave the register file while the other two occupy R6:R7 and R8:R9 in either order. Removing any one of the three pairwise checks in a temporary copy broke the capacity proof.

The prototype excludes recomputation and scratch borrowing, so exactly one spill is the minimum for this example. The placement proof alone says nothing about storing or recovering authority.

## C01.4 — Protected spill slot eligibility

[The slot rule](../theories/spill_slot.kleis) takes a trusted manifest row from an already admitted frame. The caller supplies the row corresponding to the index. Frame admission has already checked non-overlap. The rule requires a valid index, matching requested and declared offsets, pointer flags 3, and exactly 16 bytes with 16-byte alignment.

The rule reuses Anka’s `frame107_local`, `frame107_lookup` and `kind107_spill`. It checks frame geometry, context, domain, activation, generation equality and liveness. In the two-local example only offset 16 is eligible. In a separate one-local example either 0 or 16 fits a 32-byte frame. The retirement witness derives liveness from `frame107_alive`.

Temporary mutations confirmed that the tests detect ignoring the requested offset, bypassing context ownership and forcing liveness.

## C01.5 — Typed store into a protected local

[The PSTORE model](../theories/pstore.kleis) uses the C01.4 frame with its base mapped to byte zero of stack object 11, generation 9. A prepared, typed 16-byte write must target offset 16. The model checks source shape, slot eligibility, exact request identity, a live ticket, current write permission and serialization before exposing effects. Anka's `machine107_typed_byte` and `machine107_typed_tag` share a terminal stage. The observer rebuilds each committed word from eight little-endian bytes and checks `kind107_transport`.

The scope is a captured ordinary scoped pointer or canonical null stored into a preauthenticated local. Source authentication, destination mapping and Fabric decisions are trusted inputs. The model assumes a stable descriptor table. The protected kind and unchanged handle preserve the reference to that authority. Heap-specific transport, concurrent changes and the runtime implementation remain outside this proof.

A successful null store clears the old tag and bytes. A denied null store preserves them. For every noncommitted stage, arbitrary old bytes and tags are unchanged. The suite caught four temporary mutations that swapped the payload words, discarded the source tag, exposed bytes prematurely or bypassed write permission.

## C01.6 — Reload the committed cell

[The PLOAD model](../theories/pload.kleis) reconstructs the C01.5 handle and cursor from the committed bytes and reads the resulting kind. It compares the two words with the trusted binding, then checks the current descriptor independently of the stack cell generation. The fixture uses descriptor slot 7 in domain 4 with a 16-byte view. A cursor at 16 may be transported. Dereference requires a separate access check.

The model reuses `machine107_pload`, `repr107_lookup`, `ptr107_view` and the pair-update functions. The success witness restores R6:R7. A second witness recycles the descriptor between store and reload and verifies that R8:R9 and its prior tag survive rejection. Untagged zero words reload as null and clear the old tag, subject to the same slot and read checks. Four temporary mutations exposed missing cursor comparison, ignoring epoch changes, swapping words and committing a tag on failure.

The caller supplies a free destination, an authenticated local address, the trusted cell binding, current descriptor information, backing validity, permission and snapshot status. The model covers scoped pointers and null. Heap and opaque tokens, exact fault classes and the runtime remain outside these checks.

## C01.7 — Protected byte-read equivalence

[The PREAD model](../theories/pread.kleis) compares the original pair with the actual register observations after C01.5 and C01.6. Both prior operations must commit. The fixture places the 16-byte source local at 32768 and the spill at 32784. Offset 3 holds 42 and every other source byte holds 255. R12 receives the zero-extended result on success and retains its previous value on failure.

For both allowed destination pairs and every cursor from 0 through 16, the two paths agree on read acceptance, R12 and the address of any successful read. The quantified check varies the old R12, descriptor epoch, lifetime, allocation generation, rights, mapped object and offset, and Fabric permission. Both paths observe the same read-time state. A separate check establishes that ordinary access accepts exactly offsets 0 through 15. A reloaded null is also rejected.

This comparison assumes a scoped non-union local, a fixed domain and shared memory contents. The model combines descriptor and allocation liveness into one input and treats Fabric admission as an input. It compares rejection without distinguishing fault classes. Four temporary mutations dropped the restored tag, bypassed Fabric on the restored path, overwrote R12 on failure and changed the expected fixture byte. The checks detected each mutation.

## C01.8 — PMOV and register reuse

[The pressure trace](../theories/pmov.kleis) follows three distinct pointer values. A points to the byte 42 at cursor 3. B and C are independently issued tagged temporaries with distinct handles and cursors.

| After operation | R6:R7 | R8:R9 | Spill local | R12 |
| --- | --- | --- | --- | --- |
| Entry | A | Free | Empty | 99 |
| PMOV | A | A | Empty | 99 |
| PSTORE from R8:R9 | A | A | A | 99 |
| Assign B and C | B | C | A | 99 |
| Last use of B | Free | C | A | 99 |
| PLOAD into R6:R7 | A | C | A | 99 |
| PREAD from A | A | C | A | 42 |

Free means available for allocation. B's bits remain until overwritten. The model passes the moved words and tag to PSTORE, then reconstructs PLOAD inputs from the cell. A quantified check covers both pair orders, every cursor through one-past, arbitrary read admission and previous R12. The trace requires exact restoration of A and preservation of C. Ordinary scalar moves can reproduce A's bits but clear its tag, preventing the spill.

The schedule requires distinct pairs and a free PMOV destination. These are allocator choices. Temporary issuance, the last use of B, local addressing and successful authentication in the main trace are supplied inputs. Separate checks reject unauthenticated moves, premature reuse and live-value clobbers. This is a Kleis model of one schedule. It does not derive liveness or run regalloc2.

Four temporary mutations dropped the moved tag, ignored a failed spill, redirected the reload over C or retained B's old handle. All were detected.

## C01.9 — PUNFRAME and stale access

[The retirement trace](../theories/punframe.kleis) continues C01.8 after a successful byte read. C01.8 now checks the spilled words and protected tag against A as well as checking the restored pair. This lets the exit checks use the same handle, cursor and tag for both paths. The quantified trace covers both pair orders and byte offsets 0 through 15. A one-past cursor cannot complete the initial read.

| Operation at cursor 3 | Descriptor for A | Spill binding | R12 |
|---|---|---|---|
| PREAD before exit | Live | Present | 42 |
| PUNFRAME of activation 7 | Retired | Removed | 42 |
| PREAD through the restored pair | Fault | Removed | 42 |
| PLOAD from the old local | Retired | Fault on reload | 42 |

A successful exit restores the parent cursor from 32768 to 32800. A wrong top leaves the cursor, descriptor and binding intact. The [negative suite](../theories/punframe_false_witnesses.kleis) also checks context, domain, control, event restoration and outstanding leases.

The model assumes that stale register bits and nonzero spill bytes remain available. It removes the protected binding at object 11, backing generation 9, offset 16, the fixture's only pointer cell. It checks preservation of unrelated keys and owners. This follows the distinction between scope retirement and cell removal in Anka's `leave_pointer_frame` and `retire_pointer_frame`.

For reuse, assume activation 8 occupies the same addresses and a trusted issuer publishes descriptor slot 7 at epoch 2. Holding the allocation generation and mapping fixed isolates the epoch check. The new handle can read every byte. The old handle cannot, even with a valid tag. Reload authentication independently requires a current handle and a matching protected binding for this nonzero payload. The model checks P107 admission predicates with supplied control and lease flags. It does not execute frame creation, the runtime or a register allocator.

Four temporary mutations kept the descriptor alive, kept the binding, bypassed the top check or accepted the old epoch for reads. Each caused an explicit Z3 disproof in the positive suite.

## Kleis work

Use the sibling Anka checkout read-only. From a file under `anka-cranelift/theories/`, one import of `../../anka/theories/anka107_pointer_frames.kleis` brings in the chain below. The [tested import example](C01-reuse.md) exercises this path. Keep architectural definitions in Anka and allocator policy here.

| Anka theory (prefix `anka107_pointer_`) | Reuse in C01 | Passed | Disproved |
| --- | --- | ---: | ---: |
| `metadata` | `ptr107_current`, `ptr107_access` for lifetime and access | 65 | 61 |
| `representation` | `repr107_lookup`, `repr107_transport`, `repr107_null` for descriptor and payload checks | 57 | 50 |
| `concurrency` | `conc107_commit`, `conc107_retire` for authority changes | 88 | 81 |
| `kind_abi` | `kind107_pair`, `kind107_spill`, `kind107_typed_storage` for legal pairs and typed cells | 91 | 79 |
| `machine` | `machine107_pair_transition`, `machine107_raw_reg_tag`, `machine107_pload` for instruction effects | 84 | 76 |
| `events` | Event restoration contracts for later interruption cases | 30 | 30 |
| `encoding` | `encoding107_valid` for the P107 instruction subset | 49 | 49 |
| `frames` | `frame107_local`, `frame107_disjoint`, `frame107_lookup`, `frame107_alive` for slot geometry and retirement | 56 | 56 |

The eight base suites passed 520 named examples. Their eight `_false_witnesses` companions yielded 482 explicit Z3 disproofs. Run each separately. Importing definitions does not run the upstream examples. These counts cover the listed files only.

### Scope of the local checks

The local suites split the trace across the instruction models. `pmov.kleis` composes the pressure schedule, `punframe.kleis` continues through retirement, and `acceptance.kleis` checks the boundary conditions. Each has a matching false-witness suite.

A legal pair can still be reserved. A valid spill address alone does not prove a typed store occurred. Require an actual pointer-slot declaration and bind the reload to the stored cell, generation, tag and payload. State which authentication and permission flags come from the environment. Do not assume the desired result by setting those flags. The P107 ABI describes an earlier subset. Consult Anka's `anka110_calls_layout_core.kleis` before extending the experiment to TC144 calls.

Define pre-state, permitted edits and resulting state independently of the property being tested. Compare live values and guest-visible memory, allowing register renaming and private spill storage. Record the first failing operation and fault category. A rejected operation must preserve its protected destination and payload. Do not assume that earlier successful instructions roll back.

### Failure cases

- Odd pair start, overlapping live scalar, or scratch clobber during a spill.
- Writing either lane with a scalar instruction, even when the bits are unchanged.
- Reconstructing authority by loading two integer words.
- Misaligned, undersized, undeclared or scalar-only pointer spill slot.
- Raw LD or ST in protected mode, including a scalar spill.
- Out-of-bounds access, stale generation, expired scope or unauthorized store.
- Inserting PMOV after authority expires but before the source program would use the pointer. Expose the earlier fault and reject the transformation unless its safety is established.

For C01's successful round trip, assume stable authority and no intervening call, event or revocation. State that assumption in the witness. Use a separate failing case to show why it matters. Treat a compiler's decision to reject an unsafe edit separately from a guest instruction fault.

## C01.10 — Acceptance and handoff

**Decision — proceed with a restricted Rust regalloc2 experiment.** The supplied schedule preserves A and C, returns the reference byte and rejects stale authority after exit. Limit the experiment to one straight-line, call-free region with stable authority and an admitted private pointer slot. Reject an edit when its safety depends on an unknown lifetime, a scalar spill, a live destination or unavailable scratch.

### Observed trace

A starts in R6:R7 with handle 4294967303, cursor 3 and tag 1. R12 starts at 99. The reference is the direct read used by C01.7 and C01.8. It has no simulated pressure. Compare the live result at the read, allowing private spill storage and register renaming.

| Observation | Direct reference | Protected edits | Scalar-copy attempt |
|---|---|---|---|
| Copy to R8:R9 | A stays in place | PMOV preserves both words and tag 1 | Two scalar writes reproduce both words with tag 0 |
| Store to private slot | No store | PSTORE commits both words and tag 1 | First fault at PSTORE, invalid source tag. The slot is unchanged |
| Pair reuse and reload | No edits | B and C occupy both pairs. After B dies, PLOAD restores A and preserves C | Stopped before reuse |
| PREAD | R12 becomes 42 | R12 becomes 42 | Unreached, R12 remains 99 |
| After PUNFRAME | Same A lifetime ends | Restored read and old spill reload both fault | Unreached |

The table combines the scalar-copy witness with C01.5's rejected-store preservation check. C01.9 checks retirement on the edited path. The model compares selected observations and does not simulate two complete machines. Inputs include temporary issuance and liveness, PLOCAL address resolution, authentication, Fabric admission and protected exit checks. No call, event or revocation intervenes during the successful round trip.

**Smallest unsafe edit.** Start with expired A and R0 equal to 0. The source writes 1 to R0 and then faults at PREAD. Insert PMOV before the write and the move faults first, leaving R0 at 0. [C01.10](../theories/acceptance.kleis) obtains authentication from descriptor lookup and checks both live and expired snapshots. Reject this insertion even though the eventual fault stages match. The check uses the shared P107 raw-address predicate for protected LD and ST, without decoding instructions.

### Reproduction

Run `python3 scripts/check-c01.py` from this project. The [runner](../scripts/check-c01.py) sets `KLEIS_ROOT` to the sibling Kleis checkout and runs the [individual commands](../README.md) in order by suite, pairing each with its negative file. It checks exit codes, named successes and individual Z3 disproofs. The earlier upstream counts above are separate from this run.

| Local suites | Passed | Explicitly disproved |
|---|---:|---:|
| C01.1–C01.3 partition, interference and pressure | 10 | 13 |
| C01.4–C01.6 slot, store and reload | 19 | 48 |
| C01.7–C01.9 read, move and retirement | 21 | 33 |
| C01.10 acceptance | 4 | 3 |
| Total | 54 | 97 |

The runner repeats two positive suites in temporary copies. Removing the source tag check in PSTORE breaks the C01.8 scalar-copy rejection. Extending scalar allocation through R7 breaks C01.10's quantified lane exclusion. Both mutations produced the expected named disproof.

### Next experiment

Represent R6:R7 and R8:R9 as two physical locations in a separate register class. Force three live pointer values, inspect the actual edit stream and verify the private spill slot is typed, 16 bytes and 16-byte aligned. Keep R10:R11 available for PLOCAL and reject cycle breaking that would clobber it. Record the first unsupported edit. If the schedule passes, lower it through Asm64 and compare emulator observations with the reference. [C02.1](C02-allocator.md) tested Rust allocation. Guest emission and emulator execution remain open.

## Source inspection baseline

C01.10 used the sibling checkouts below. This prototype directory has no independent Git revision.

- Kleis CLI 1.0.0 with `KLEIS_ROOT` at checkout `732189a80d2a874b77bf32636fbc4708d6b869d1`. Its untracked geometry directory is unrelated. The binary's build revision was not independently verified.
- The eight imported Anka P107 theory files matched HEAD. The Anka working tree includes changes to `src/anka64/core.rs` (working blob `ae0aff25d34558e981ba172ddfed3b90aa725180`). No runtime code ran. Wasmtime was clean.

- Anka HEAD `1251412f5cb0dda221c3d966429eeabf4d9d75f7` with local TC144 changes. See `src/anka64/core.rs` for `write_register`, `pointer_move` and `p107_encoded_frames_transport_call_spill_and_retire_escape`. See `src/anka64/pointer_frames.rs` for frame validation and prohibited raw operations.
- Wasmtime HEAD `e3a9996d5c77248abe5a096face4f16cfad1fb8d`, regalloc2 0.15.4. Under `cranelift/codegen/src/`, inspect `isa/mod.rs` for integer pointer types, `machinst/vcode.rs` for allocation edits, and `machinst/abi.rs` for spill/reload generation. A pair of independent integer allocations does not express Anka's tag invariant.

# C03.1 — Cranelift integration architecture

## Cranelift 0.127.0 port

The current [runner](../scripts/check-c03.py) uses Wasmtime v40.0.0
(`0807b003ef6250372b57cc083d2df28f8728abee`) to match the pinned Rust
frontend. The 0.140.0-dev results below describe the original development.
The build extracts the pinned Wasmtime source privately and reads the
existing files in `~/git/cee/anka`, including local work.

- The probe and CLIF reader use regalloc2 0.13.3 and enable Cranelift's
  unwind feature. The standalone project retains regalloc2 0.15.4.
  Both use scalar registers R0–R5 and indivisible pairs starting at R6
  and R8. The staged allocator receives the registers in ascending order.
- The patch retains fixed result constraints, caller clobbers and
  return markers. Cranelift 0.127 has no `ExtFuncData.patchable` field.
  The RISC-V control uses `iconst` and `iadd` because its direct VCode
  entry skips the pass that expands `iadd_imm`. The control stops before
  instruction emission.
- The [original SHA-256 values](../verification/reference/c03/c03-0.140.sha256)
  came from the six modules saved before the port. The explicit
  `--verify-port` check compares all six staged outputs before publishing
  any of them. Keep this historical baseline independent of subsequent
  format changes in Anka.

Run from the repository root with the locked dependencies available.
Use the first command for the focused check or the second for the full sweep.

```sh
python3 -B scripts/check-c03.py --aom --verify-port
python3 -B scripts/check-c03.py --verify-port
python3 -B scripts/check-c03-qemu.py
```

| Original modules | Verification on 0.127.0 |
| --- | --- |
| C03.10 main | 704 bytes unchanged. Direct and linked execution returned 73. |
| C03.12 caller, callee | 816 and 704 bytes unchanged. Both link orders returned 74. |
| C03.13 sum, first, second | 1,072, 704 and 704 bytes unchanged. All six link orders returned 164 in the reference emulator and development QEMU. |

A direct binary comparison matched all six saved files. Flipping one
bit in each of six temporary copies, one file at a time, triggered the
hash check in every case. The full sweep covered 984,312 CLIF/VCode
checks, zero allocation differences, 40,512 guest and retirement
comparisons and 110,080 injected faults.

The [host Rust audit](Native-kernel-clif.md) separately verified all 15
selected kernel functions at both IR stages. The six modules still come
from constructed CLIF. Connecting rustc to protected Anka64 lowering
remains open.

## Decision

Run the Anka audit **after register allocation and before emission**. Borrow the exact function and output that Cranelift will emit. Keep pointer identity in a dedicated machine operand class through allocation. Compute one checked mapping from logical spill slots to protected locals and use it for both code and frame metadata.

For the first execution test, use an isolated Cranelift source copy under the prototype's build directory. Add a test module inside codegen so it can use internal interfaces. Use the existing files in `~/git/cee/anka` and leave both sibling projects unchanged. Defer ISA registration, a public target triple and a general calling convention.

C03.1 implements the allocator-facing part here. The standalone program constructs `Pressure`. The isolated [C03.2 probe](#c032--cranelift-vcode-probe) adds Cranelift without changing the standalone dependency graph.

## What the checkout permits

Inspected Wasmtime `e3a9996d5c77248abe5a096face4f16cfad1fb8d`, cranelift-codegen 0.140.0-dev, regalloc2 0.15.4. Locations below are relative to `../wasmtime/cranelift/codegen/src` at that revision.

| Source | Consequence for Anka |
|---|---|
| `lib.rs:50,77–82`, `machinst/mod.rs:297–306` | Codegen re-exports MachInst and MachInstEmit. The machinst module is private. VCode, LowerBackend and the required ABIMachineSpec are absent from those exports. A separate dependency alone cannot implement the standard backend path. |
| `isa/mod.rs:109–134,267,473` | Lookup has no Anka target. Both pointer type helpers construct integer types. A 64-bit address says nothing about protected authority. |
| `machinst/vcode.rs:530–556,1596–1682,1788–1795` | VCode collects operand effects, implements regalloc2::Function and allocates virtual registers via rc_for_type. Its entry arguments can appear as an Args instruction. Its return predicate also includes traps. |
| `machinst/compile.rs:20–95`, `isa/riscv64/mod.rs:68–106` | The reference backend lowers and allocates into a reusable context, then passes its output to VCode::emit. Insert the Anka check between these calls. The stock checker is flag-controlled. |
| `machinst/vcode.rs:783–803,1112–1143` | Frame layout precedes emission. Register copies use canonical_type_for_rc and gen_move. Spills and reloads use the ABI. A stack-to-stack edit reaches a panic, so reject it earlier. |
| `machinst/abi.rs:422–428,625–633,1184–1191,2595–2636` | The ABI maps a spill to a byte offset and constructs one machine instruction per access. Its stack hooks receive StackAMode and a canonical type. A protected local index must be recovered from the validated mapping. |

## Executable boundary

[Allocation](../verification/main.rs) uses Ion through `run_with_ctx` with SSA validation and the checker enabled in both profiles. The [sweep](../verification/regalloc/sweep.rs) reuses one context across all feasible inputs. Consume the borrowed output before allocating the next function. When Cranelift owns allocation, pass its output straight to the audit. A second allocator run could choose a different schedule.

[Replay](../verification/regalloc/audit.rs) and [lowering](../backend/plan.rs) now accept `&impl regalloc2::Function` and `&Output`. The plan retains the original instruction indices. [Guest emission](../verification/reference/mod.rs) checks their order and uses them to look up allocations. A regression exchanges B and C definitions while leaving all edit bytes intact. Encoding alone accepts that stream and the guest builder rejects it.

The current audit admits one nonempty straight-line SSA block, early uses, late definitions, no clobbers and one to three protected cells. The operand interface cannot tell a call from an ordinary instruction with the same register effects. A target-specific opcode check must establish stable authority, exclude calls, traps and revocation boundaries, and distinguish a genuine return before replay. Frame ownership and scratch availability are still fixture inputs.

## Minimum backend work

1. **Preserve meaning before allocation.** Start with explicitly constructed Anka machine operations for local creation, byte access and return. Each protected value gets one Vector-class vreg. Reserve Vector exclusively for protected values in the experiment. Reject ordinary SIMD, scalar conversions and unclassified pointer sources. A future CLIF frontend needs explicit protected operations with appropriate memory and fault effects. Inferring authority from an integer, vector width or a mutable value-number table would be unsafe.
2. **Model whole pairs.** In get_operands, expose a single use or def for each pair. Reserve R6 and R8 as pair starts, R0–R5 for scalar allocation and R10:R11 for address materialization. Keep scalar aliases of every reserved lane out of the environment. Ensure rc_for_type and canonical_type_for_rc round-trip a single register for the isolated carrier type. Generic edits retain the class and lose the original value type.
3. **Validate before emitting.** Use the original VCode and allocation for replay. Reject unsupported effects and mismatched frame declarations before creating bytes. The prototype returns a complete plan or an error. Native integration should return a codegen error at this point because MachInstEmit::emit itself returns no Result.
4. **Emit through one path.** For the first test consume the checked plan directly. For native VCode emission use gen_move for PMOV and target spill/reload pseudos in gen_store_stack and gen_load_stack. Expand each pseudo into PLOCAL R10 followed immediately by PSTORE or PLOAD with displacement zero. Never emit the plan and the generic edit loop together. Account for both words in size bounds.
5. **Bind frame data to code.** Request two 8-byte slots per protected value. The generic offset is stackslots_size plus slot index times word size. Check the area, alignment, class and range before looking up the local. Slot 2 maps to local 2 or 4 depending on the layout. Reuse the same map for TC144 metadata and probes. Keep mixed scalar spills outside this first test.
6. **Preserve fault order.** A protected move can fault. Never mark an explicit observable PMOV as a freely removable copy. Restrict inserted moves to the audited stable region. The expired-pointer example in [C01.10](C01-prototype.md#c0110--acceptance-and-handoff) is the negative control.

## Verification and next gate

Run `cargo test --locked`, `cargo test --locked --release` and `cargo run --locked --release -- --sweep`. Both profiles passed 51 tests. Context reuse preserved all 3,969 feasible inputs, 120 schedules and 7,938 direct/allocated comparisons. Formatting and project Clippy passed.

**C03.2 proposal** — In the isolated codegen test, first capture a real VCode operand stream and its borrowed allocation before emission. Use a built-in backend as a control to verify access to the hooks. Its ordinary integer or SIMD operands must never authorize protected emission. Then introduce the six-operation Anka machine fixture at that boundary. Compare instruction indices, operand assignments and ordered edits against the standalone cases `68000000`, `68008060` and `00060806` for one, two and three cells respectively. Any schedule difference needs independent replay and guest comparison. Only an actual Anka VCode execution establishes that the backend path works.

## C03.2 — Cranelift VCode probe

Run `python3 scripts/check-c03.py` from this project. The [runner](../scripts/check-c03.py) archives the pinned Wasmtime commit from the sibling Git checkout, applies a [small codegen patch](../backend/cranelift/codegen.patch) to a temporary copy under `target/c03.2`, and builds a separate locked binary. The first build may download crates. Temporary sources are removed on exit. Cargo artifacts remain under `target/c03.2/cargo`. Ordinary `cargo test` runs the standalone tests independently.

### Two controls

The [codegen module](../backend/cranelift/anka.rs) constructs an integer CLIF function returning its argument plus seven. The RISC-V backend's compile_vcode lowers and allocates it. We stop before native emission and inspect the borrowed output. The three machine instructions use integer register 10 with no allocation edits. Protected admission and replay both reject the stream.

The second control substitutes Cranelift's DummyUse for AnkaRead in the unconstrained fixture. Its Vector operand shape, value identities and allocation pass replay. Opcode admission rejects it before protected emission. This isolates a semantic distinction that the allocator interface cannot express.

### Positive path

The isolated RISC-V instruction enum hosts AnkaDef, AnkaRead and AnkaPair pseudos. The probe uses the control function only to initialize block order and ABI structures. It constructs the six Anka operations directly with VCodeBuilder in reverse order. Cranelift allocates I8X16 carrier vregs, collects operands through MachInst and exposes the resulting VCode as a regalloc2 function. Only the explicit fixture receives Anka's machine environment and two-word Vector spill rule. Routing these pseudos to the RISC-V instruction encoder is an error.

The [driver](../verification/reference/c03/probe.rs) checks the opcode sequence, compares operands with consistent vreg renaming, and runs Ion and its checker on the actual VCode. In this build the first three user vregs are 192–194. We compare instruction offsets into the allocation table, physical assignments, spill counts and each ordered edit including its program point. The borrowed VCode result goes through Anka replay, protected lowering, Asm64 and differential guest execution. The standalone allocation is the comparison baseline only.

| Trace printed by the probe | Protected cells | Feasible cases with that count | Allocation differences |
|---|---:|---:|---:|
| `68000000` | 1 | 2,665 | 0 |
| `68008060` | 2 | 1,196 | 0 |
| `00060806` | 3 | 108 | 0 |

All 3,969 feasible inputs matched. Both layouts passed all 7,938 direct versus allocated comparisons. All 120 distinct schedules passed retirement probes in both layouts. The standalone suite passed 51 tests in debug and release. Formatting and project Clippy passed.

### Boundary and next step

At C03.2 only the integer control ran CLIF lowering. The protected path starts at VCode construction and uses the project's Anka emitter. There is no registered Anka TargetIsa or native Anka VCode::emit implementation. The opcode gate covers this fixed fixture only. Both paths use the same pinned Ion allocator, so the emulator comparisons supply the behavioral check.

**C03.3 handoff** — Lower a minimal, explicitly protected input into these pseudos. Establish the origin of each protected value and the order of observable operations before register allocation. Retain the identical-operand negative control and reject ordinary integer and SIMD sources before they can acquire authority.

## C03.3 — Protected CLIF lowering

Run `python3 scripts/check-c03.py` from the project root. The isolated runner reuses the C03.2 patch and build directory. It prints the admitted CLIF, the negative control results and three representative VCode traces. The [protected lowerer](../backend/cranelift/protected.rs) replaces the hand-built six-instruction array with a walk over a verified Cranelift function.

### Input contract

The trusted builder creates a private table of five function references and a one-block function. Direct calls to those references are markers for local creation and observation. The lowerer consumes them before allocation. They generate no guest calls. The two-result return is a CLIF return. The RISC-V ABI scaffold enables implicit structure returns for the two vector results, but never emits a return sequence for this function.

| Order | Required CLIF effect | Machine pseudo |
|---|---|---|
| 1 | Produce A from the registered local A marker | AnkaDef |
| 2 | Read that exact SSA value | AnkaRead |
| 3 | Produce B from the registered local B marker | AnkaDef |
| 4 | Produce C from the registered local C marker | AnkaDef |
| 5 | Observe B and C in that order | AnkaPair |
| 6 | Return A and C in that order | AnkaPair with exit set |

Cranelift first verifies the function. Anka then checks block shape, instruction order, exact registered references, argument and result counts, and SSA identities. Only admitted local results receive a protected virtual register. The map from CLIF Value to Reg resolves subsequent uses. Each I8X16 carrier must fit one virtual register. The lowerer constructs the operations in source order and pushes them backward as VCodeBuilder requires. Register constraints are supplied independently by the sweep.

The authority decision depends on the trusted builder retaining the reference table for this particular function. I8X16, the printed name and the numeric reference in isolation do not establish provenance. The printed CLIF is diagnostic output. This probe does not import arbitrary textual CLIF.

### Negative controls

All seven bad inputs must pass Cranelift verification and fail Anka admission before allocation. They substitute an integer constant, a vector constant, a different import with the same name and signature, an early B definition, a read of A in place of B, a return of B in place of A, or exchanged B and C issuers.

The C03.2 integer backend control remains separate. The identical-operand vector control now replaces AnkaRead after CLIF admission. Register replay accepts its operands and the opcode check blocks protected emission.

### Scope

This is a custom CLIF-to-VCode pass for one protected program. It runs before any general CLIF optimization. At C03.3 the Anka fixture supplied the frame, local contents and guest behavior. The experiment uses Cranelift's VCodeBuilder and the existing Anka emitter, with no registered Anka TargetIsa or native Anka VCode::emit path.

### Results and next experiment

All 3,969 feasible register constraint inputs matched the standalone operands after renaming, physical assignments and ordered edits. Both layouts passed 7,938 direct versus allocated comparisons. All 120 distinct schedules passed retirement checks. The standalone suite passed 51 tests in debug and release. Formatting and project Clippy passed.

**C03.4 handoff** — Carry local identity, cursor and byte operands through the protected pseudos into guest emission. Vary those inputs independently of the register constraints and compare against a direct reference. Retain equal-cursor cases so a wrong descriptor cannot hide behind matching cursor bits.

## C03.4 — Data operands from CLIF to Anka64

Run `python3 scripts/check-c03.py`. The isolated runner prints an admitted function and the one-, two- and three-cell traces. Each registered local issuer now consumes three explicit i32 constants in order. This excerpt creates A at byte 3 of local 0 and writes 42.

```clif
v0 = iconst.i32 0
v1 = iconst.i32 3
v2 = iconst.i32 42
v3 = call fn0(v0, v1, v2)
```

The [lowerer](../backend/cranelift/protected.rs) requires the three immediately preceding literal SSA values in that order. The cursor must fit a 16-byte local (0–15) and the byte must be 0–255. In the shared layout all three addresses use local 0 with distinct cursors. Independent data locals must be a permutation of 0, 2 and 3. The frame layout is trusted separately. The scalar arguments cannot designate a pointer spill cell or introduce pointer authority.

[AnkaDef](../backend/cranelift/codegen.patch) carries the three checked immediates. The [bridge](../backend/cranelift/anka.rs) extracts them from the finalized instruction stream. They add no virtual registers or allocation edits. The [guest builder](../verification/reference/mod.rs) takes the allocated definitions from VCode and the direct guest from the original input. The two paths share Asm64 helpers. The harness independently compares source triples with VCode fields and decodes the emitted local, cursor and byte immediates. It also checks intermediate reads, final bytes, descriptor identities and tags. Retirement probes use the selected A local and cursor and check the supplied child bytes.

### Coverage

The [driver](../verification/reference/c03/probe.rs) crosses all 3,969 feasible register constraints with both layouts and four data profiles per layout. Each row lists A, B and C as (local, cursor, byte).

| Profile | Shared | Independent |
|---|---|---|
| Baseline | (0,3,42) (0,4,17) (0,5,73) | (0,3,42) (2,3,17) (3,3,73) |
| Byte changes | (0,3,255) (0,4,0) (0,5,128) | (0,3,255) (2,3,0) (3,3,128) |
| Cursor changes | (0,15,42) (0,0,17) (0,9,73) | (0,15,42) (2,0,17) (3,9,73) |
| Boundary or permutation | (0,0,0) (0,15,255) (0,1,1) | (3,3,42) (0,3,17) (2,3,73) |

The wrong-local regression exchanges A and C local indices with equal cursors. The guest still returns 42 and 73 and has distinct tagged handles. Decoding the definitions against the source exposes the error. A second regression exercises byte and cursor boundaries through a register swap and stack reuse, then changes B's cursor or byte and checks rejection.

The original seven CLIF negative cases remain. Seven additional cases reject spill or unavailable locals, cursors −1 and 16, bytes −1 and 256, and a shared address collision. All must pass ordinary CLIF verification first.

The program still has six observable operations and a trusted frame schema. The eight input profiles sample the data space. Only register constraints are exhaustively enumerated. The isolated prototype still uses the project's emitter and a RISC-V scaffold.

### Results and next experiment

All 31,752 comparisons passed with zero allocation differences. One, two and three spill cells accounted for 21,320, 9,568 and 864 comparisons respectively. All 960 schedule, layout and data-profile combinations passed retirement checks. The standalone suite passed 53 tests in debug and release. Formatting and project Clippy passed.

**C03.5 handoff** — Replace the guest builder's instruction-index dispatch with an ordered stream of typed operations decoded from VCode. Exercise an additional observable read and reject a missing or reordered operation before emitting bytes.

## C03.5 — Typed guest operations

The [operation types](../backend/operations.rs) describe three definitions, individual reads of A and B, a joint observation of B and C, and the return of A and C. The [VCode decoder](../backend/cranelift/anka.rs) walks the finalized instructions in order, records each definition register and its local, cursor and byte, and identifies each use by its defining register. It rejects foreign opcodes, repeated definition registers, unrecognized uses and any difference from the expected source operations.

The [guest emitter](../verification/reference/mod.rs) validates the entire stream, original instruction order and register assignments before creating an assembler. Instruction indices link operations to allocation records and insertion points. The operation variant selects what to emit. Retirement checks consume the same stream.

### Additional read

Run `cargo run --locked -- --early-b` for the standalone swap demo. Run `python3 scripts/check-c03.py` for the isolated Cranelift path. The longer program has seven observable operations.

```text
DefineA → ReadA → DefineB → ReadB → DefineC → ObserveBC → ReturnAC
```

The additional CLIF read uses the registered read_b marker with B's exact SSA value. Its operand is unconstrained, preserving the original eight register constraints. The allocated guest emits one PREAD into R4 for the additional read. The direct reference creates B, reads it and reuses its register for C. The harness checks the tagged B pair before the read and R4 immediately afterward. The default demo observes B = 17, A = 42 and C = 73.

The normal reference and allocated instruction streams must contain zero NOPs. The harness checks the early read instruction directly so that a skipped read of zero is detectable without a sentinel write. Negative tests deliberately substitute NOPs for missing operations. The stale-access probe uses a NOP in place of the live control's PMOV to keep the faulting instruction at the same PC.

### Regressions and coverage

Removing the early B read or moving it after C's definition in finalized VCode fails admission before allocation. Standalone tests also corrupt the typed stream before emission, reorder original instruction indices, and replace the emitted early read of zero with a NOP. The last mutation fails the instruction check even if the result register already contains zero.

Each program runs all 3,969 feasible register constraints with two layouts and four data profiles. The sweep compares each allocation with the standalone version of the same program. Retirement probes run once per distinct schedule, layout and profile.

| Program | One cell | Two cells | Three cells | Distinct schedules | Retirement combinations |
|---|---:|---:|---:|---:|---:|
| Original | 21,320 | 9,568 | 864 | 120 | 960 |
| Early B read | 22,168 | 9,008 | 576 | 108 | 864 |

The source contract admits these two straight-line programs. General control flow, arbitrary input programs and native Anka target registration remain outside this experiment.

All 63,504 comparisons passed with zero allocation differences. All 1,824 retirement combinations passed. The standalone suite passed 55 tests in both debug and release. Formatting and project Clippy passed.

**C03.6 handoff** — Derive the ordered effect contract from verified CLIF and check it independently against decoded VCode. Exercise multiple reads and reordered legal uses while retaining the origin, fault-order and no-padding checks.

## C03.6 — Ordered read effects

The verified CLIF walk records each definition and its data, the initial A read, the ordered reads between the B and C definitions, the joint B/C observation and the A/C return. Each extra read must use the registered marker and its matching SSA definition. The walk produces a separate operand list for lowering. The finalized VCode decoder identifies roles by definition registers and reconstructs the effects from opcodes, registers and immediates. Allocation requires an exact match with the CLIF record.

Both BABA and ABBA are legal source sequences. Changing BABA into ABBA during lowering fails even though both end in A. Other controls remove a read, duplicate one or move it across C's definition. The CLIF controls include passing A to B's read marker. A protected read can fault, so repeated reads stay in order even if they produce equal bytes. The guest checker verifies each extra PREAD, its tagged pointer and its result before the next instruction can overwrite R4.

In case `00060800` with BABA, Ion reloads A into a pair still holding A. Replay proves the spill cell and destination hold the same live SSA value. Lowering checks the reload site and omits both the scratch PLOCAL and the PLOAD. The raw allocator edits remain available for comparison. Neither guest uses NOP padding.

Run `python3 scripts/check-c03.py` to repeat the four sweeps. Each uses 3,969 feasible constraints, two layouts and four data profiles.

| Extra reads | One cell | Two cells | Three cells | Retirement combinations |
|---|---:|---:|---:|---:|
| None | 21,320 | 9,568 | 864 | 960 |
| B | 22,168 | 9,008 | 576 | 864 |
| BABA | 18,256 | 13,496 | 0 | 1,576 |
| ABBA | 18,256 | 13,496 | 0 | 1,560 |

All 127,008 comparisons passed with zero allocation differences. All 4,960 schedule, layout and profile combinations passed retirement checks. The standalone suite passed 57 tests in debug and release. Formatting and project Clippy passed.

The prototype still requires one straight-line block with fixed definition and return order. The sweep covers the four sequences above. It makes no exhaustive claim for arbitrary read sequences.

**C03.7 handoff** — Inject a fault at an intermediate read in each longer sequence and verify that execution stops at the expected operation with no later effects.

## C03.7 — Intermediate read faults

Run `cargo run --locked -- --reads BABA` or `cargo run --locked -- --reads ABBA`. The normal runs establish that both guests complete successfully. For each interior read, the probe boots a fresh guest and runs the same instruction stream up to that read. It checks all prior ordered read results and verifies the target PREAD encoding, source identity and live tag. No instruction is inserted or padded.

The harness writes the source register's existing bits through Anka's ordinary register API. It verifies that only the source pair's tag clears. The original PREAD must then report `ControlFlowViolation` at its own PC. The PC, registers, remaining tags, frame depth and all 4 KiB of stack memory must match their post-injection state. Execution ends at the fault, before the next read, C's initialization or frame teardown. The harness does not resume the faulting guest.

In BABA the targets are A and B. In ABBA both targets are B, distinguished by their position even when the data bytes match. Regression tests reject a fault during B initialization and a different faulting PREAD at the selected PC.

The Cranelift probe runs these checks once per distinct schedule, layout and data profile. Each qualifying combination exercises two read positions in each of two guests. The original and single-B programs have no interior read.

| Reads | Combinations | Verified faults |
|---|---:|---:|
| BABA | 1,576 | 6,304 |
| ABBA | 1,560 | 6,240 |

All 12,544 injected faults passed. The full `python3 scripts/check-c03.py` run passed 127,008 successful-path comparisons with zero allocation differences and 4,960 retirement combinations. All 60 standalone tests passed in debug and release. Formatting and project Clippy passed.

**C03.8 handoff** — Exercise all A/B read sequences through length four on a representative set of register constraints. Check repeated uses, spill reloads and fault order against the same CLIF contract.

## C03.8 — Short read sequences

Run `python3 scripts/check-c03.py`. The probe enumerates every A/B sequence of length zero through four, including the empty sequence, repeated reads and leading A reads. Each order uses the same CLIF admission, finalized VCode decoding, allocation comparison, identity replay, no-padding check and guest execution as the full sweeps.

| Constraints | Why they are included |
|---|---|
| `00000000` | Leave all eight operands free |
| `68000000` | Force A between pairs |
| `68600000`, `68060060` | Exercise the moving B and moving C fixtures |
| `68008060`, `00060806` | Exercise the swap and three-cell fixtures |
| `00060800`, `00080600` | Mirror the pair assignments for C and exercise reloads |

The exact edit schedule depends on the reads. With `AAB`, `AABB`, `BAAB` and `BBAA`, each of `00060806`, `00060800` and `00080600` leaves the original A live in one pair after reloading A into the other. Ion then asks to copy A back. Replay verifies both distinct pairs hold the same live SSA value before lowering omits that PMOV. The raw edit remains in the allocator comparison. Self-copies and repeated moves in the same direction between two original instructions still fail. Every source read remains observable.

The matrix runs two layouts and four data profiles per order and constraint. The 1,984 comparisons used one cell 856 times, two cells 1,088 times and three cells 40 times. Retirement passed for 1,752 distinct order, schedule, layout and profile combinations. All 4,528 interior fault checks passed across direct and allocated guests.

The four full sweeps also passed their original 127,008 comparisons with zero allocation differences, 4,960 retirement combinations and 12,544 injected faults. Those sweeps overlap the matrix on four read orders. All 62 standalone tests passed in debug and release. Formatting and project Clippy passed.

**C03.9 handoff** — Enumerate all 3,969 feasible register constraints for every short read order and execute one representative of each distinct allocation and ordered edit schedule per layout and profile. Keep checking the CLIF and VCode contract for every input before grouping equivalent schedules.

## C03.9 — Exhaustive short read coverage

Run `python3 scripts/check-c03.py`. The isolated probe checks all 31 distinct A/B orders of length zero through four, including the empty order. Each order runs all 3,969 feasible combinations of the eight register constraints. This includes the C03.8 sample and the four earlier full sweeps in a single pass. Up to four orders run concurrently, each with its own allocator context and schedule map.

Every order and constraint pair has a standalone Ion reference allocation. For both frame layouts and each of four data profiles, the probe verifies CLIF, decodes VCode, compares the ordered effects with the requested program, checks operand constraints and compares the allocation with the reference. It then replays pointer identities, checks the frame and lowers and assembles the edits. All of these checks run even for previously seen schedules.

Execution can be shared only within an order, layout and data profile. The schedule key includes instruction allocation offsets, operand allocations, spill slot count and every ordered move with its insertion point, source and destination. This preserves allocation differences even when redundant edits emit no bytes. A repeated key must reproduce the same encoded edits. The first representative enters the map only after direct and allocated guest comparison, no-padding checks, interior fault probes and retirement checks succeed.

The per-order baselines in `verification/reference/c03/probe.rs` come from the standalone allocator. They count inputs by spill cell count and distinct schedules before multiplying by eight layout and profile combinations. A three-read order has one interior fault site and a four-read order has two. Each site runs on both guests.

| Extra reads | Orders | CLIF/VCode checks | Schedules across orders | Guest comparisons | Injected faults |
|---:|---:|---:|---:|---:|---:|
| 0 | 1 | 31,752 | 120 | 960 | 0 |
| 1 | 2 | 63,504 | 259 | 2,072 | 0 |
| 2 | 4 | 127,008 | 592 | 4,736 | 0 |
| 3 | 8 | 254,016 | 1,306 | 10,448 | 20,896 |
| 4 | 16 | 508,032 | 2,787 | 22,296 | 89,184 |
| **Total** | **31** | **984,312** | **5,064** | **40,512** | **110,080** |

All 984,312 checks matched the standalone allocation. All 40,512 guest comparisons and retirement combinations passed, as did 110,080 injected faults. The 62 standalone tests passed in debug and release. Formatting and project and probe Clippy checks passed.

### Direct boot control

The C03.9 sweep constructs CLIF fixtures inside an isolated Cranelift tree. It does not invoke `rustc_codegen_cranelift`. After allocation, `backend/encoding.rs` and `verification/reference/mod.rs` use Anka's `Asm64` to assemble the edits and original instructions. The guest harness appends frame metadata at an eight-byte boundary, seals an in-memory Fabric object and boots it through the kernel. The alignment bytes lie beyond the executable code size. C03.10 retains this direct path for comparison with linked execution.

**C03.10 handoff** — Add an AOM emission and link test for one protected function. Package the emitted Anka64 code with the symbol and frame information required by the protected linker path. Compare the linked image's guest behavior with the existing direct boot control before adding a Rust frontend.

## C03.10 — Protected AOM link

Run `python3 scripts/check-c03.py --aom` from the project root. The default command also runs this test before the C03.9 sweep. The script saves the verified relocatable module to `target/c03.10/main.aom` after the requested checks pass.

The input is the independent-local ABBA fixture with constraints `68008060`. The probe verifies CLIF, checks the finalized VCode operations and operands, runs Ion and lowers the audited edits. The Anka assembler emits the original instructions and protected edits. The AOM writer in `backend/aom.rs` consumes these bytes directly. There is no ELF or Mach-O conversion and no `rustc_codegen_cranelift` frontend yet.

### Two version fields

The **AOM container is v6**. Its version is the little-endian word at byte offset 8. The **protected manifest is v7**. Its version is the word at offset 8 within the read-only data section. Anka's `aom.rs` and `pointer_frames.rs` check the two versions independently, as does the guest linker in `userspace/system/compiler/ankald.c`.

| Module component | Offset | Bytes |
|---|---:|---:|
| AOM v6 header | 0 | 112 |
| Anka64 code | 112 | 152 |
| Protected v7 frame manifest | 264 | 248 |
| Exported `int main(void)` symbol | 512 | 192 |
| End of module, zero relocations | 704 | 0 |

The single leaf function has no imports, literals, statics or call sites. The linker supplies the 32-byte merged empty call table when building the closed image. Direct boot constructs that table separately. No NOPs were added.

### Link and execution checks

The script copies Anka's Rust sources into its temporary build tree. A probe-only adapter in `verification/reference/c03/ankald_bridge.rs` calls the crate-private protected module validator and linker wrapper without changing the sibling checkout. It bootstraps extended CC_B, compiles the real `ankald.c`, and runs the resulting linker in Anka userspace. The protected wrapper validates the linked result. This is a structural link and test boot. It does not establish production publication or producer provenance.

The probe checks the selected entry, code span, alignment and complete linked metadata. It seals and boots the linker's 432 bytes unchanged. It verifies the ordered reads, pointer identities and frame teardown against direct execution. The boot entry has no caller, so both paths stop after PUNFRAME and before RET. The fixture leaves C's initialized byte in R0. The checks require R0 = 73, R12 = 42 and R5 = 73.

Negative controls corrupt the module manifest, rename the export so that `ankald` reports missing entry status 8, and alter the linked PFRAME. Each must fail at its own validation boundary.

Both the focused link check and full run passed. The full sweep verified 984,312 inputs with zero allocation differences, 40,512 guest and retirement comparisons and 110,080 injected faults. All 63 standalone tests passed in debug and release. Formatting and project and probe Clippy checks passed.

**C03.11 handoff** — Emit a caller and callee as separate protected modules. Exercise a typed import and CALL relocation through `ankald`, then check the return value and frame retirement across the linked call.

## C03.11 — Cross-module calls

Run `python3 scripts/check-c03.py --aom` for the single-module and cross-module checks. Omit `--aom` to include the exhaustive read sweep. The script builds the userspace linker once. C03.11 wrote the following AOM v6 objects with v7 protected manifests. C03.12 now saves the byte-identical pair under `target/c03.12/`.

| File | Bytes | Contents |
|---|---:|---|
| `target/c03.11/caller.aom` | 816 | Asm64 caller exporting `int main(void)` and importing `int read_abba(void)` |
| `target/c03.11/callee.aom` | 704 | Cranelift ABBA fixture exporting `int read_abba(void)` |

The caller uses PFRAME, CALL, ADDI, PUNFRAME and RET. The unresolved CALL has zero displacement. Its single four-byte `AOM_RELOC_CALL_PC22` relocation at code offset 4 names symbol index 1 with addend zero. Both objects pass independent admission. The guest linker resolves the import and merges the frame manifests. The probe decodes the signed word displacement in the linked image and checks the destination before boot. Neither function contains a NOP.

| Module order | Main entry | CALL PC | Target PC | Word displacement | Resume PC |
|---|---:|---:|---:|---:|---:|
| Caller, callee | 0 | 4 | 20 | +4 | 8 |
| Callee, caller | 152 | 156 | 0 | −39 | 160 |

The adapter uses Anka's `select_direct_application_entry` to bind the selected entry to the sealed image and its generation before execution. This keeps the initial PC and protected frame selection consistent when main is second. The raw boot descriptor starts at offset zero. The kernel applies the validated entry binding.

The callee runs the same ordered read and pointer checks as the direct guest. Frame depth goes from one to two and back to one. The actual RET resumes the caller with R0 = 73 and its stack pointer restored. ADDI produces 74. The harness checks that PUNFRAME restores the original stack pointer and leaves depth zero. It stops before the outer RET, which has no caller.

A second caller replaces ADDI with PREAD from the callee's escaped A pair. Both link orders preserve the pair and tag through RET, then fault at that read without changing the PC, registers or frame observation. The negative controls also reject a nonzero CALL placeholder, an unresolved import (status 4), duplicate definitions (3), a return type mismatch (5) and redirection to a different export with the same signature.

This test covers direct calls with a zero-argument scalar signature. The caller is an assembly harness. General CLIF call lowering and Rust frontend integration remain open.

The focused AOM run and full run passed. The sweep verified 984,312 inputs with zero allocation differences, 40,512 guest and retirement comparisons and 110,080 injected faults. All 64 standalone tests passed in debug and release. Formatting and project and probe Clippy checks passed.

**C03.12 handoff** — Lower the scalar caller from verified CLIF. Derive its typed import and relocation from the actual call site, model register clobbers and compare both link orders with the Asm64 caller.

## C03.12 — Scalar caller from CLIF

Run `python3 scripts/check-c03.py --aom` for the caller, linker and execution checks. The full command `python3 scripts/check-c03.py` also runs the exhaustive read sweep. Both save the verified pair under `target/c03.12/`.

### Caller lowering

The isolated codegen extension in `backend/cranelift/caller.rs` constructs and verifies a single CLIF block equivalent to `return read_abba() + 1`. The input is a direct external call, an i64 constant, an integer add and a return. The caller and imported function must each take zero parameters and return one i64. This maps to Anka's `int(void)` signature. The admission check follows the actual CLIF function reference and SSA operands. It also checks the external symbol and the signed 18-bit ADDI range.

The caller shares the callee's VCode builder. It folds the constant into the add and emits three machine operations. The finalized decoder checks the target, immediate and register dependencies against the CLIF contract. The emitter uses the decoded operations and Ion allocations. It records the assembler position when emitting CALL and writes a zero-displacement placeholder with a `CALL_PC22` relocation for the decoded import.

| Machine operation | Allocator contract | Anka64 instruction |
|---|---|---|
| External call | Defines R0 and clobbers R1–R5, R6:R7 and R8:R9 | CALL |
| Add immediate | Uses R0 then defines R0 | ADDI |
| Return | Uses R0 | PUNFRAME and RET |

PFRAME precedes the call. The allocator represents each protected pair with one vector-class register. R10:R11 and the remaining reserved registers are outside the allocation pool. R0 is a fixed result definition. The executable fixture requires no edits, spill slots or NOPs.

### Verification

The probe compares all 816 bytes of the generated caller with the independent C03.11 Asm64 reference, including its typed import and relocation. It sends the generated module and the 704-byte Cranelift callee to the real userspace `ankald` in both orders. The callee returns 73, the caller adds one and both frames retire. The stale-pointer control remains an assembly fixture. The format stays at AOM v6 with a v7 protected manifest.

An alternate import and a negative immediate check that emission follows the source. Negative controls cover a colocated target, a different scalar width, the wrong returned value, an out-of-range immediate, a self-import and mutations of the finalized target and addend.

An allocation-only VCode test keeps a scalar and a protected pair live across a second call. It requires Ion to save both before the call and reload each from its own spill location afterward. The regalloc2 checker also runs. This test does not execute those spills. The executable caller currently accepts the single zero-argument call pattern above. A general calling convention and a Rust frontend remain outside the probe.

Both AOM runs passed. The exhaustive sweep verified 984,312 inputs with zero allocation differences, 40,512 guest and retirement comparisons and 110,080 injected faults. All 64 standalone tests passed in debug and release. Formatting and project and probe Clippy checks passed.

**C03.13 handoff** — Execute a verified CLIF caller that keeps the first result live across a second imported call. Lower the scalar spill and reload into a checked caller local, verify both relocations and compare the final sum and frame retirement with a direct reference.

## C03.13 — Scalar spill across calls

The verified CLIF caller computes `read_first() + read_second()` in that order. Each import has the signature `int(void)`. The two ABBA callees return 73 and 91. Ion saves the first R0 result in scalar spill slot 0. Lowering checks that the slot maps to a non-pointer local within the caller frame and that the scratch pair is available. It obtains local authority in R10:R11 separately for the store and the reload. The observed reload register was R5. The caller adds R5 to R0 and retires its frame in ten instructions total, with no NOPs.

Run `python3 scripts/check-c03.py --aom` to generate `target/c03.13/{sum,first,second}.aom`. All three use AOM v6 and protected frame manifest v7. The 40-byte caller has CALL_PC22 relocations at byte offsets 4 and 16. The probe checks both call targets, each return and the two operands before addition. Checking only the sum would miss swapped targets. Controls also cover a reload before the second call and a reload that overwrites its result.

The independent assembly reference and all six protected link orders finished with R0 equal to 164, the original stack pointer and zero live frames. The direct boot check stops before the root RET. The full sweep passed 984,312 CLIF/VCode checks with zero allocation differences, 40,512 guest and retirement comparisons and 110,080 fault probes. All 65 standalone tests passed in debug and release.

### QEMU development application

After generating the modules, run `python3 scripts/check-c03-qemu.py` with a compatible sibling `anka-qemu` build. Use `--qemu PATH --ankald PATH` to select a matched emulator and guest linker. The script packages each module order with the development application packager and checks the kernel's guest exit report independently of the emulator process status.

The existing local emulator rejected AOM v6 at admission with `UnsupportedVersion(6)`. For this run we relinked the existing QEMU objects in a temporary directory with the bridge built against the current Anka tree and supplied a current guest ankald binary. All six orders reported `Anka64 KERNEL EXIT code=164 steps=91 tcg=13`. The installed sibling build remains unchanged.

## C03.14 — Reproducible QEMU integration

The regular sibling `anka-qemu` build now admits AOM v6 with protected frame manifest v7. The generator emits v7 frame-only fixtures. The bridge routes PFUNC, PCALL, PARG and PVA to Anka's protected execution logic. The raw board rejects all four without frame authority. The native verifier compares linked instruction traces against the Rust reference and checks that successful runs actually execute all four opcodes. A local callback exercises PFUNC where the imported callback fixture skipped it.

### Reproduce

Use the sibling layout and build commands in the [self-hosting plan](C03-self-hosting.md). The two clean builds used separate directories with the same integration sources, the checksum-verified QEMU 10.2.0 tarball and decoder, and existing build tools. Each built a new Cargo target, QEMU tree, emulator, guest linker and fixtures. The bridge workspace uses `bridge/Cargo.lock` with Cargo locked. Both clean tests used the smoke script's default sibling paths. The installed checkout passed a separate incremental build and default smoke test.

- Anka TC144 revision `796765f53f39982bf286288305ea723692c2d913` with the default compiler-run policy v5. The selected features are `qemu-frames` and `qemu-kernel`.
- QEMU integration base `c048ac420daa866a27c558d0d99dfc98d1e4e4f3` with the local C03.14 changes. Wasmtime revision `e3a9996d5c77248abe5a096face4f16cfad1fb8d`. macOS arm64, Rust 1.98.1 and Apple Clang 21.0.0.
- The guest linker is 95,904 bytes. Its SHA-256 is `05ce0332b91f914e705ad73e41df446002d1cf6680ac03bf936876e2ca838ea4`. The two independently generated sets of three Cranelift modules matched byte for byte. All 114 selected build outputs matched across the two clean builds and the installed checkout, including the guest linker, fixtures and traces. The host emulator binaries had different hashes. Each embeds its own build path.

### Acceptance

| Check | Observed result |
|---|---|
| Anka frame loader in ordinary release and with qemu-frames | Four passed in each configuration |
| Decoder and bridge | 57 descriptors, 512 probes, six Rust tests and 106 diagnostic plus 86 production C checks |
| Q04 and Q05 | 34 scalar programs, 56 memory and control programs, 12 frame programs, four event programs |
| Admission and authority | 19 frame rejections including malformed and obsolete metadata, two revocations and five linked input rejections including obsolete AOM |
| Q06 | Kernel and console checks passed. Ten linked applications matched 20,958 reference steps, including the expected expired-cursor fault |
| Cranelift | Guest exit 164 in all six orders on each clean build and on the installed build |

The C03.13 CLIF fixtures still compile on the host. QEMU uses Anka's Rust bridge and development application path. C03.15 extends this path with a two-file workload and the compiler bootstrap.

## C03.15 — CC2 fixed point under QEMU

The sibling `anka-qemu` project now provides `python3 -B bench/fixed_point.py`. Run it after the native QEMU build. The private VM uses the pinned bridge lockfile, the QEMU 10.2.0 build and an instrumented copy of Anka TC144 at `796765f53f39982bf286288305ea723692c2d913`. See `anka-qemu/docs/C03.15-cc2-fixed-point.md` for execution counts, controls and reproduction steps.

The host supplies CC_A. The private QEMU worker runs the extended CC_B bootstrap, compiles CC2_0, ankapp and ankald and executes both self-compilation generations. The canonical witness checks the immutable 117,755-byte input, two sealed publications and both compiler images. The second generation uses the first linked compiler at its verified entry. A separate Anka reference repeats the same witness without relay instrumentation.

Both engines produced identical AOM v6 modules of 737,248 bytes and identical linked images of 470,344 bytes with entry 261,376 and literal start 0. The linked code has zero NOPs. Both rebuilt applications exited with 42 through the direct process-entry syscall. Tampered compiler bytes and a changed entry failed the publication checks.

The two-file smoke workload compares every-instruction dispatch with batching. The full run uses QEMU TCG for fresh MOVI results, reuses those results by exact word within one stage and retains Anka Rust execution for the other operations. The host still orchestrates the stages. [C03.16](C03-self-hosting.md#c0316--put-the-build-under-guest-control) moves the build sequence and artifact handoffs under guest control. Guest rustc remains a later milestone.

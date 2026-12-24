# C02.1 — Standalone pointer allocation

Stock regalloc2 0.15.4 (the version in Wasmtime's lockfile) can allocate the [C01](C01-prototype.md) pressure fixture. The [Rust driver](../verification/main.rs) uses Ion with SSA validation and the regalloc2 checker. The [independent replay](../verification/regalloc/audit.rs) follows value identities across actual edits and rejects schedules outside this fixture.

Each pointer is one virtual register in the otherwise unused Vector class. Physical encodings 6 and 8 each denote a whole pair. Int has only R0–R5. No class gets dedicated scratch. R10:R11 stays available for PLOCAL. A pointer takes two aligned 8-byte logical spill slots. The client maps slot 0 to the private pointer local at frame offset 16. regalloc2 has no knowledge of the protected tag, slot declaration or lifetime.

## Reproduction

```bash
cargo test --locked
cargo run --locked
cargo clippy --locked --no-deps --all-targets -- -D warnings
```

The first definition and use of A require different locations to force a move. B and C have unconstrained register operands in the default experiment. Both are used together while A remains live. B then dies and the final instruction requires A and C together. These are synthetic operands in a single block, without a calling convention.

| Observed event | R6:R7 | R8:R9 | Private cell |
|---|---|---|---|
| Define A | A | — | — |
| Move A for fixed use | A | A | — |
| Spill A | A | A | A |
| Define B then C | C | B | A |
| Last use of B alongside C | C | B | A |
| Reload A | C | A | A |

The default plan needed exactly three edits. The output labels PMOV, PSTORE and PLOAD describe proposed lowering of generic moves. Only opaque identities are replayed. The fixture assumes stable authority, one admitted frame and no intervening calls or events. It does not issue capabilities, execute guest instructions or establish the final byte value.

## First unsupported edit

Pin only B's definition to R6:R7. Ion inserts a fourth edit moving B to R8:R9 before defining C. Its checker accepts the allocation. The original replay rejected the additional move because C01 only established the move of A. Pinning both B's definition and last use to the same pair permits either order without that extra edit. Tests retain all three cases. [C02.7](#c027--moving-b-under-pressure) now accepts the fourth edit under explicit conditions.

## C02.2 — Protected instruction plan

[Lowering](../backend/plan.rs) consumes typed edits from the successful replay. The original operations appear as markers to preserve instruction order. The program only returns a complete plan after all checks succeed.

| Before original operation | Protected instructions in order |
|---|---|
| Use A | `PMOV R8, R6` |
| Define B | `PLOCAL R10, 1` then `PSTORE R8, R10, 0` |
| Return A and C | `PLOCAL R10, 1` then `PLOAD R8, R10, 0` |

Each register names the low lane of a pair. The reload targets whichever pair B freed, including R6:R7 in the alternate schedule. Operand order follows Anka's `src/anka64/isa.rs` and the indirect operations in `core.rs`.

Three numbers refer to different things. Allocator slot 0 maps to frame local 1 at byte offset 16. PLOCAL takes the local index and produces its address, so the memory displacement is zero. Both accesses rematerialize the address in R10:R11 and consume it immediately. Neither relies on scratch contents surviving the intervening operations.

The [C01.4 fixture](../theories/spill_slot.kleis) supplies an already admitted 32-byte frame. The planner checks the aligned span without wrapping, the first scalar local and the exact writable pointer cell with flags 3, length 16 and alignment 16. It checks supplied liveness, context, domain, activation, backing generation and scratch availability separately at store and reload. The fixture supplies these snapshots. Runtime authentication, Fabric permission checks and tag effects still belong to Anka.

All 12 tests passed with `cargo test --locked` and `cargo test --release --locked`. The five new tests cover exact instruction order for both pair assignments, malformed layouts, owner or lifetime changes, either busy scratch lane and the unsupported B move. This experiment still assumes stable pointer authority throughout the admitted region.

## C02.3 — Asm64 round trip

[The encoder](../backend/encoding.rs) uses the sibling Anka library as a Cargo path dependency. The driver passes the checked C02.2 plan to Asm64, takes its little-endian byte stream and decodes each four-byte word through Anka. It checks the word count, legality, operation, register fields and immediate against the original typed edit. PSTORE's value source occupies rd. Its address pair occupies rs1.

| Edit byte offset | Little-endian bytes | Default plan |
|---|---|---|
| 0x00 | `00 00 18 9a` | `PMOV R8, R6` |
| 0x04 | `01 00 80 b6` | `PLOCAL R10, 1` |
| 0x08 | `00 00 28 a6` | `PSTORE R8, R10, 0` |
| 0x0c | `01 00 80 b6` | `PLOCAL R10, 1` |
| 0x10 | `00 00 28 a2` | `PLOAD R8, R10, 0` |

The alternate schedule ends with `00 00 a8 a1` for R6. The offsets count only edit bytes. The CLI interleaves them with synthetic instructions to show insertion points. Guest execution still requires a protected frame, real definitions and uses of A, B and C, and a way to observe the result.

Run the commands above plus `cargo test --locked --release`. All 17 tests passed in each profile. Five new tests pin the default bytes, exercise the alternate reload, reject all 160 single-bit mutations, detect incomplete or reordered streams and reject invalid operands before assembler assertions. The assembler and decoder share Anka's ISA description. The fixed byte fixture provides a separate regression check.

Anka HEAD was `1251412f5cb0dda221c3d966429eeabf4d9d75f7`. Local edits were present. The tested Git blob IDs were `16507116dc11f175bbccce4e555bbced2a6d22a3` for `src/anka64/isa.rs` and `3badaccbd4d366fc7b3838e29dd9e97eea14d1fd` for `src/anka64/desc.rs`. Cargo.lock does not pin the contents of a path dependency.

## C02.4 — Protected guest execution

Run `cargo run --locked` for the edit listing and differential result. The [guest harness](../verification/reference/mod.rs) boots two fresh Anka kernels and steps each core against its own Fabric. The allocated guest interleaves the verified C02.3 words with Asm64 definitions and uses at the original instruction boundaries. The direct guest creates A and C without pressure or spills. Each guest owns a sealed image, a 32-byte frame and a private typed spill local.

| Observation | Direct | Allocated |
|---|---|---|
| A at cursor 3, final PREAD into R12 | 42 | 42 |
| C at cursor 5, final PREAD into R5 | 73 | 73 |
| Intermediate reads of moved A, B and C | Omitted | 42, 17, 73 |
| Active frames after PUNFRAME | 0 | 0 |

A, B and C use distinct cursors 3, 4 and 5 into the same scalar local. This keeps the C01 two-local layout and exercises cursor preservation. It leaves independent descriptor identities for another fixture. The harness compares both register words of A and C with their own earlier snapshots, checks both protected tags before retirement and checks the final bytes against explicit expectations. Handles are local to a run. The guest steps through PUNFRAME and stops before the required terminal RET because boot supplies no caller. This is a bounded core test, without process exit or scheduler execution.

### Admission and regression checks

The public `Kernel::boot` path reads version 7 metadata from the sealed image. The fixture encodes the same local declarations used by lowering, with no literals, statics or calls. At the time of C02.4 the separate `admit_frame_image` helper required version 6 while the canonical parser accepted version 7. The [frame-loader regression](#frame-loader-regression) covers the subsequent fix. The harness uses `qemu-frames` for `frame_observation` only. It runs on Anka's Rust emulator.

The 22 debug and release tests include both physical pair assignments. Three negative guest tests check that an undeclared local prevents admission, replacing PLOAD with NOP leaves the wrong live value, and a scalar self-copy of R8 preserves the bits but causes a control-flow fault at PSTORE. Mutations occur after byte verification to exercise the emulator. Project formatting and Clippy passed. The sibling Anka library emitted existing warnings.

At the C02.3 Anka HEAD, the tested source blob IDs were `ae0aff25d34558e981ba172ddfed3b90aa725180` for core.rs, `c4882c485154952d89193bbc0de55efbdbba7b29` for os.rs and `fe6db83bfd2f4796e3f3b90b1639154c8e727270` for pointer_frames.rs.

## C02.5 — Independent handles at equal cursors

The [guest harness](../verification/reference/mod.rs) runs both layouts with `cargo run --locked`. The second frame has four 16-byte locals. Its base stays at 0x8000 and its stack top moves to 0x8040. Anka issues each descriptor during PFRAME. The locals share a stack backing object.

| Local index | Frame offset | Role | Cursor | Byte |
|---|---:|---|---:|---:|
| 0 | 0 | A | 3 | 42 |
| 1 | 16 | Typed spill for A | 0 | — |
| 2 | 32 | B | 3 | 17 |
| 3 | 48 | C | 3 | 73 |

The [layout check](../backend/plan.rs) keeps the pointer cell at index 1 and checks the offset, length, alignment and flags of every local. Only the fixture setup and metadata change between layouts. Both use the same C02.3 edit bytes for a given pair assignment.

The harness captures A before the move. While A is spilled, it checks B and C against A's snapshot and each other. All three handles must be nonzero and distinct, with cursor 3. Before PUNFRAME, A and C must still have their original handle and cursor words and valid pair tags. The direct reference uses only A and C. Across runs the harness compares read results because each kernel issues its own handles.

Both reload destinations passed. A deliberate three-PMOV swap through R10:R11 after the final reads preserved both tags, both cursors and the result bytes 42 and 73. The snapshot comparison rejected the swap. Omitting PLOAD instead left B in A's pair and produced 17. Other tests rejected a guest using B's local for C, overlapping local declarations and a second pointer cell.

All 27 tests passed with `cargo test --locked` and `cargo test --locked --release`. Formatting and project Clippy passed. This run uses the same kernel boot path as C02.4 and does not exercise the separate frame-only loader.

### Frame-loader regression

The local Anka fix delegates version checking to the canonical parser. Run `cargo test --locked frame_loader` to compare the public VM loader with the kernel boot reference. The [tests](../verification/protection/frame_loader.rs) use fresh sealed images and run the same core checks through PUNFRAME. The CLI continues to use kernel boot.

All eight VM executions matched the four kernel reference executions across shared and independent layouts, direct and allocated guests, and version 7 metadata with or without the empty TC144 call table. The VM loader rejected version 6 with unchanged registers, PC and frame state. All 29 project tests passed in debug and release. The Anka core.rs working blob was `f61035b30f58626e58673b271f8ba1fbf36d7aa2`.

## C02.6 — Frame retirement on Anka64

The [retirement harness](../verification/protection/retirement.rs) boots a sealed image through the kernel. A parent calls the C02.5 allocated guest. Only the callee's PFRAME index changes. After reading 42 and 73, the callee executes PUNFRAME and RET. The parent verifies the restored stack pointer, one remaining frame and the escaped pair's original words. The caller tests access directly or calls a sibling whose stack pointer matches the retired callee's. The new spill cell must yield untagged null before the probe stores a fresh pointer.

| Probe | Stale case | Live control at the same PC |
|---|---|---|
| PREAD through restored A | Fault, R12 stays 42 | Fresh pointer reads 91 |
| PLOAD through escaped R10:R11 | Fault, R0 stays 99 | Fresh slot reloads a pointer that reads 91 |

Each run checks that the old and fresh handles differ and their cursors match. The stale run keeps the tagged pair with NOP. The control substitutes a fresh pair with PMOV. Anka reports the general ControlFlowViolation fault for pointer failures. The harness requires the precise probe PC, unchanged registers, tags and frame depth, and successful execution of the matching live control. It cannot observe a finer internal fault reason. Live runs retire all frames before stopping at the root RET.

Run `cargo test --locked guest::retirement` for 32 guest executions across the two layouts, two pair assignments, two operations, two stack scenarios and live or stale authority. All 31 project tests passed in debug and release. The harness uses synthetic calls with an empty call table. It does not implement a general calling convention.

## C02.7 — Moving B under pressure

Pin only B's definition to R6:R7 with [Pressure::moving_b](../verification/main.rs). Ion emits a second PMOV R8, R6 at edit byte offset 0x0c, between the definitions of B and C. The four allocator edits lower to six protected instructions (24 bytes).

| After operation | R6:R7 | R8:R9 | Private cell |
|---|---|---|---|
| Define B after spilling A | B | A | A |
| Move B | B | B | A |
| Define C | C | B | A |
| Read B and C, then reload A | C | A | A |

[Replay](../verification/regalloc/audit.rs) checks the first row before accepting the move. This lets B overwrite A's redundant register copy. C can then reuse B's original pair. The reload follows B's last use. At C02.7 replay admitted only the original and extended schedules in this straight-line region. The C01 Kleis results cover the original schedule only.

The [guest](../verification/reference/mod.rs) captures B at definition and checks both words and the pair tag before B's last use. Both layouts read B = 17 and match the direct guest on A = 42 and C = 73. The new schedule also passes 16 retirement probes across both layouts, with and without stack reuse. Stale access faults and live controls read 91.

Replay rejects a missing spill and omitted, reversed or duplicate B moves. Separate emulator tests replace the move with NOP or clear its destination tag with a scalar self-copy. Both mutations are detected before the read in both layouts.

Run the reproduction commands above and `cargo test --locked --release`. All 35 tests passed in both profiles. Formatting and project Clippy passed.

## C02.8 — Value identity and liveness

[Replay](../verification/regalloc/audit.rs) counts remaining uses from the original SSA operands. It tracks which value occupies R6:R7, R8:R9 and the private spill cell. Every definition and edit must preserve the last copy of each value with pending uses. Each use checks its assigned pair, any fixed register constraint and the exact value before decrementing the count. Copies from uninitialized or dead locations and redundant writes of the same value are rejected. Replay checks edit ordering and bounds before iteration.

The [moving C fixture](../verification/main.rs) pins C's definition and A's return to R6:R7. Ion emits four edits (24 bytes after lowering).

| Point | Edit | Reason it is safe |
|---|---|---|
| Before A's first read | PMOV R8, R6 then spill R6 | Both pairs contain A and the private cell is free |
| After B's last read | PMOV R8, R6 | C replaces dead B |
| Before return | Reload A into R6 | R8 now holds C |

The [guest](../verification/reference/mod.rs) records C's definition pair and the actual B and C use pairs separately from the return pairs. Moving C before B's last read loses B and fails replay. Tests also cover dead sources, clobbering the sole spilled copy, swapped operands, fixed constraints, uninitialized sources and malformed edit ordering.

Run `cargo run --locked` for all three schedules. Both layouts return A = 42 and C = 73, with B = 17 in the allocated guest. Retirement checks reject stale reads and reloads while live controls read 91. All 42 debug and release tests passed. Formatting and project Clippy passed.

### Limits and next experiment

The verifier assumes the same straight-line, call-free pressure fixture, stable authority and one typed spill cell. This is a Rust runtime check. The C01 Kleis proof scope is unchanged. Pin B's last use to R8 and A's return to R6 instead of pinning C's definition. Ion uses a second 16-byte cell at logical slot 2 to break a swap. C02.8 rejected this case. C02.9 adds the second cell and retains rejection for undersized frames.

## C02.9 — Protected register swap

[Pressure::swap](../verification/main.rs) pins B's last use to R8 and A's return to R6. Ion emits seven edits. The [replay](../verification/regalloc/audit.rs) tracks both register pairs and both protected cells independently. Each cell occupies two aligned 8-byte allocator slots. [Lowering](../backend/plan.rs) appends a writable 16-byte pointer local only when Ion requires four slots. The original data local indices stay fixed.

| Layout | Frame bytes | A at logical slot 0 | Temporary B at logical slot 2 |
|---|---:|---|---|
| Shared | 48 | Local 1, offset 16 | Local 2, offset 32 |
| Independent | 80 | Local 1, offset 16 | Local 4, offset 64 |

A stays spilled while B and C trade pairs. PSTORE saves B from R6, PMOV copies C from R8 into R6, and PLOAD restores B into R8. After the last B read, C moves back into R8 and A reloads into R6. Each memory operation uses a fresh PLOCAL in R10:R11 with zero displacement. The eleven edit instructions occupy 44 bytes. The two temporary PLOCAL indices differ between layouts.

Both allocated guests read B = 17 and match the direct results A = 42 and C = 73. Redirecting B's reload to A's cell fails byte verification and, when injected afterward, fails the identity check before B's read. Other regressions cover slot aliasing, uninitialized reloads, stack-to-stack copies, inconsistent slot counts and malformed local declarations.

The [retirement harness](../verification/protection/retirement.rs) probes A and both spill addresses. For the temporary address it inserts a PLOCAL just before the child retires. Both layouts pass with and without stack reuse through kernel boot and VM admission. Stale accesses fault, fresh cells yield untagged null before use and live controls read 91.

Run the reproduction commands above plus `cargo test --locked --release` and `cargo fmt --check`. All 46 tests passed in both profiles. Formatting and project Clippy passed. The prototype supports one or two typed cells in the straight-line pressure fixture under stable authority. The C01 Kleis checks still cover the original schedule.

## C02.10 — Generated differential tests

Run the [sweep](../verification/regalloc/sweep.rs) with `cargo run --locked --release -- --sweep`. Replay a case with `cargo run --locked -- --case 00060806`. The default command still prints the four named demonstrations.

Each case has eight digits in operand order. A zero allows either register pair, 6 fixes R6:R7 and 8 fixes R8:R9.

| Digit positions | Operands |
|---|---|
| 1–2 | A definition and first use |
| 3–4 | B definition and C definition |
| 5–6 | B and C at their joint use |
| 7–8 | A and C at return |

Of 6,561 combinations, 2,592 force different simultaneous operands into the same pair. The generator excludes these before allocation. Every remaining case must pass SSA validation, Ion allocation, the regalloc2 checker, replay, lowering, Asm64 verification and execution in both layouts. An unexpected failure stops the sweep with its case code.

| Protected cells | Feasible inputs | Direct vs allocated comparisons |
|---|---:|---:|
| 1 | 2,665 | 5,330 |
| 2 | 1,196 | 2,392 |
| 3 | 108 | 216 |
| Total | 3,969 | 7,938 |

All comparisons passed. The direct guest provides A = 42 and C = 73. The allocated guest also checks intermediate reads of 42, 17 and 73, pointer identities, tags and frame retirement. The harness captures A in its actual definition pair. Schedules are distinguished by operand allocations and the ordered edit positions, sources and destinations. Each of the 120 distinct schedules also runs stale and live probes in both layouts for A and every spill address, with and without stack reuse. Tests repeat the retirement probes through the VM loader.

### Third cell

Case `00060806` first exposed a third cell. Ion spills A at logical slot 0, saves C at slot 2 for return and uses slot 4 to break the B/C swap. The two C copies occupy separate typed cells. The shared frame uses locals 1, 2 and 3 (64 bytes total). The independent frame uses locals 1, 4 and 5 (96 bytes total). The edit stream is 52 bytes. Replay requires the exact set of declared cells, with no gaps or misaligned slot starts.

The sweep is part of `cargo test --locked` and `cargo test --locked --release`. Coverage counts are pinned for regalloc2 0.15.4. The exhaustive claim covers the register constraints of this single straight-line program with stable authority. It does not cover arbitrary programs, calls within the allocation region or changes in authority during a spill. The Kleis checks still cover the original C01 schedule.

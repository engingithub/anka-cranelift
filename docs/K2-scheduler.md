# K2 · Process::is_schedulable on guest state

**Passed [level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance)** on
MCPUR, MCPUR2 and standalone QEMU. This test executes the kernel's
eligibility decision. The guest caller owns a snapshot of scheduling
state. A complete scheduler still needs to maintain those fields, handle
wakeups, select a process and switch contexts.

## Compiler boundary

The input was the full current Anka library at e9d0084 with local edits.
The SHA-256 of src/anka64/os.rs was
`0e77a6d45b738581cf9d6619996571c4c3a5afb7200086cf4da100f5849ddad4`.
The shared method at line 178 is called during the run loop. The
heap-service exclusion, completion processing and process selection
surrounding that call remain outside this result.

The [cg_clif hook](../compiler/k2/schedule_hook.rs) checks the private
compiler's Rust instance, shared Process receiver, field types, lifecycle
variants and MIR calls. The [Cranelift lowering](../compiler/k2/schedule.rs)
follows the short-circuit branches, traces each reference to the receiver,
and resolves offsets to named fields using rustc's actual layout.
The verified equality and Option queries become byte comparisons. Only
the guest field index enters PADD. The host core, wait payloads, addresses
and Rust Option layouts stay outside the guest record.

This is a specialized lowering for the pinned compiler. It checks the
source span of the Running comparison as well as the IR. A source rewrite
can require a new admission check. The [controls](../compiler/k2/schedule_controls.py)
reproduce identical output with different field sizes and reject a
changed state comparison, is_some, inverted pause test and repeated field.

## Guest ABI

The [caller](evidence/k2/schedule-caller.aom) uses PFRAME and PLOCAL to
create a tagged R0:R1 pair, writes the input word from R8 into guest stack
storage with PWRITE and calls the export. The AOM takes one pointer
(type 1001) and returns a scalar (type 1) in R0. The result is one for
eligible processes and zero otherwise. The ABI assumes a trusted snapshot
with the following little-endian representation.

| Byte | Meaning |
| --- | --- |
| 0 | Running 0, Zombie 1, Free 2, Retired 3 |
| 1 | waiting_on present |
| 2 | io_wait present |
| 3 | recv_wait present |
| 4 | event_wait present |
| 5 | heap_free_wait present |
| 6 | native_paused |
| 7 | native_wait present |

The guest reads the state first, then the seven flags in order. Any
nonzero byte rejects immediately. Each flag is canonical zero or one
in the tested domain. The positive case executes 47 instructions including
the caller. A non-running state retires twelve. The caller exits before its
outer RET after restoring the frame, as in [the encoder](K2-wait-result.md).

## Evidence

The [640-byte AOM](evidence/k2/is_schedulable.aom) contains 180 bytes of
[Anka64 instructions](evidence/k2/is_schedulable.asm) and a protected v7
manifest. The [compiler dump](evidence/k2/is_schedulable.clif) records
the host IR before lowering. Both linked files are 552 bytes with 204
bytes of code and metadata at offset 208.

| Artifact | SHA-256 |
| --- | --- |
| is_schedulable.aom | `62b9adbaf3465c689f7230c95ea3f42be3184e17446d413fb7c4da9c515abc35` |
| [Predicate first, entry 180](evidence/k2/predicate-first.bin) | `0b553715a1df5d35cf88aaebb67beabcc7477264736a78b89191d8acc6d0daff` |
| [Caller first, entry 0](evidence/k2/process-first.bin) | `0ad7902a353bc28f72b2b5112c3118c718fc28995ae4e1cd9c1c71b6d6353aaf` |

The predicate-first link preserves every predicate instruction byte.
Caller-first changes the PFRAME index from zero to one through ankald.
The [reference test](../compiler/k2/schedule_tests.rs) uses a separate
Process with [inert wait payloads](../compiler/k2/oracle.py) in a temporary
Anka copy to evaluate the original Rust method. All 512 combinations
of four states and seven flags are covered, including simultaneous waits
that cannot occur under normal scheduler invariants. Only Running with
every flag clear was eligible.

Each machine executed 1,024 cases across the two link orders. The
[MCPUR2 test](../mcpur2/tests/schedule.rs) and standalone QEMU checked
the [MCPUR results and PC sequences](evidence/k2/schedule.tsv) and fetched
words. All 45 predicate instructions executed in each order. MCPUR
checked tag loss at all eight reads in both orders. MCPUR2 checked tag
loss and stale generation at all eight reads in predicate-first order.
QEMU checked both faults at all eight reads in both orders. The failed
accesses preserved CPU and stack state.

## Reproduce

Replay the pinned files from anka-cranelift with the sibling anka-qemu
checkout and its standalone build. No guest recompilation is needed.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --test schedule
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --lib scheduler_checks_authority
python3 -B mcpur2/check-cpu.py
bash ../anka-qemu/qemu/standalone.sh
```

To rebuild both K2 functions with the [pinned tools](K2-wait-result.md#rebuild-the-compiler-output)
and regenerate the oracle traces, run the following separately.

```sh
python3 -B scripts/check-wait.py --schedule --rustc-dev target/k2/rustc-dev.tar.xz
for f in is_schedulable.aom schedule-caller.aom predicate-first.bin process-first.bin schedule.tsv
do
    cmp "target/k2/$f" "docs/evidence/k2/$f" || exit 1
done
```

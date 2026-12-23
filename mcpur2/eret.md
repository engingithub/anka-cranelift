# MCPUR2.06 · Validated ERET

The [guest example](examples/eret.rs) completes a user → supervisor →
user round trip. The [recorded trace](evidence/eret.txt) shows the
successful run and a second run with only two bytes available at the
return PC. In both runs a timer arrives during service.

| Guest instruction | Effect |
| --- | --- |
| User MOVI R0,17 and TRAP 7 | Save PC 4, continuation 8, SP 0x2000 and R0 = 17. |
| Kernel ST SP,SP,-8 and MOVI R0,40 | Write the private stack and prepare the authorized R0 result. |
| Kernel ERET | Restore the user bank with R0 = 40, consume the event once and leave the timer pending. |
| User ADDI R0,R0,2 and HALT | Fetch at physical 0x5008 and finish with R0 = 42. |

[![SH04 return graph and Kleis reachability results](../docs/images/trap-return.png)](../docs/Trap-return.md)

The graph describes the [SH04 contract](../docs/Trap-return.md). The
[implementation](src/boot/entry/eret.rs) holds exclusive access throughout
one ERET step. Its private checks have no guest-visible intermediate state.

## Return boundary

1. Only the active supervisor in the service phase can return. Check the
   protected header, event sequence, boot incarnation, domain, map, unique
   launch context and saved CPU against the frozen caller. The one-slot
   profile only captures synchronous user TRAP. A second fixture with the
   same numeric board and event IDs cannot supply its frame.
2. Require quiescent live bindings. Check the exact aligned continuation
   and all four fetch bytes using the [same Fabric preflight](src/lib.rs)
   as ordinary issue. Check that SP is eight-byte aligned and SP − 8
   selects a writable word in the fixed user stack [0x1000, 0x2000).
   Preflight neither reserves a pin nor consumes a ticket.
3. Stage a copy privately. The trusted launch policy defaults to no
   result export. A matching TRAP number may export explicitly allowed
   R0–R12 lanes written by guest MOVI or ADDI during this event. Reject
   policies naming FP, LR or SP at launch. Preserve every other register,
   flags and the prior interrupt mask. Only scalar values exist here.
4. Repeat the authority, destination and quiescence checks before
   publication. Exclusive access freezes the policy and register sources.
   The fixture can inject revocation between staging and this final check.
   Successful publication releases the slot and resumes normal user
   fetch checks. A later revocation still blocks the next fetch.

## Rejection and evidence

[![Kleis Graph Editor showing a quarantined return with the frame retained](../docs/images/trap-return-quarantine.png)](../docs/Trap-return.md)

A rejected ERET withdraws the handler and blocks further issue. No staged
results become visible. The saved event remains available for containment.
In the truncated run, the saved R0 remains 17. The same rule covers
revoked text or stack, an invalid SP, stale identity and publication
failure. A user ERET after a successful return has no authority to replay
the consumed event.

Run from the repository root with Rust and Python installed.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked --example eret
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B mcpur2/check-replay.py
```

All 58 standalone tests passed across the crate's targets. The source-only checker separately compares the
guest traces and detects 28 mutations, including nine return mutations.
Fabric replay detected 48 mutations. With the sibling Anka checkout and
Kleis installed, run `python3 -B scripts/check-trap-return.py`. The
[assembler test](../tests/trap_return.rs) independently encodes the guest
program and tries a user ERET after resuming. The SH04 checker passed
19 obligations, rejected 10 false witnesses and detected 12 weakened
rules. Its 206 cases cover the model's phase, commit and lane decisions.

## Scope

The proofs apply to the Kleis model. The Rust implementation uses one
active caller, a trusted fixture launcher, process-local context IDs,
immutable mappings and serialized issue. The foreign-frame test uses
two machines. Scheduling, nested events, typed pointer tags, concurrent
revocation, timer delivery and emergency recovery remain open. The host
provisions the images and result policy. Guest instructions perform the
store, compute the result and return. [MCPUR2.07](linked-boot.md) replaces fixture
launch with reset into a linked kernel and guest-controlled user entry.

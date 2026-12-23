# MCPUR2.08 · Guest syscall policy

One release executable boots two linked ROMs. Both run the same user
program, which submits requests 1 and 2 through TRAP 7. **Changing one
byte in the guest kernel reverses the decisions.** An allowed request
returns the argument plus 40. The denial code is −1, displayed as
18446744073709551615 in the unsigned trace. User code copies the first
result into R4 and the second into R5.

| Guest comparison | Request 1 → R4 | Request 2 → R5 | Evidence |
| --- | ---: | ---: | --- |
| CMPI R2,1 | 41 | −1 | [ROM](evidence/policy-1.rom) and [trace](evidence/policy-1.txt) |
| CMPI R2,2 | −1 | 42 | [ROM](evidence/policy-2.rom) and [trace](evidence/policy-2.txt) |

The [generator](../examples/link_boot.rs) uses the MCPUR2.07 AOM v6
and ankald build path. Each image has a 40-byte header, 76 bytes of
kernel text and 32 bytes of user text. Only zero-based ROM offset 64
changes, the low byte of the comparison at kernel PC 24. Reset starts
at PC 48, the vector at PC 0 and user code at PC 4. The launch settings,
user requests, entry points and emulator are identical.

## Guest instruction paths

| Kernel PC in bytes | Effect |
| --- | --- |
| 0, 4 | Store SP on the private stack and load the event register base. |
| 8, 12, 16 | Read the TRAP number, compare against 7 and branch on mismatch. |
| 20, 24, 28 | Read the saved scalar R0, compare against the guest policy and branch on mismatch. |
| 32, 36 | Compute the permitted result and execute ERET. |
| 40, 44 | Load −1 and execute ERET. |

Both paths restore the user CPU at PC 12 or 24 according to the call
site. The [tests](tests/policy.rs) compare the whole scalar caller state
with only PC and R0 changed. They check masked kernel execution,
restored interrupt enable, a pending timer, fresh event IDs, the handler
PC sequence and consumption of the event exactly once.

[![SH04 return paths in the Kleis Graph Editor](../docs/images/trap-return.png)](../docs/Trap-return.md)

The graph covers the return checks shared by both outcomes. A policy
denial is a successful return. An invalid handler instead quarantines the
event and disables issue. The model does not prove the guest's policy.

## Experimental event interface

[ADR 0002](../docs/adr/0002-supervisor-event-reads.md) records the authority boundary and alternatives.

The [service decoder](src/boot/entry/eret.rs) implements read-only LD
at two exact addresses during supervisor service. Every read authenticates
the current frame, caller, handler and live bindings. Address 0x9020
returns the TRAP number. Address 0x9028 returns the saved scalar R0 only
when the TRAP matches the [launch binding](../docs/adr/0001-first-user-entry.md).
The handler never receives a writable frame pointer. An unknown TRAP
cannot read the argument or export R0. The two policy requests deliberately
use the same bound TRAP, so the hardware restriction cannot explain their
different results.

This MCPUR-2 experiment uses existing instruction encodings and adds
service-mode CMPI, B.EQ and B.NE. The read addresses are provisional
board choices. General memory loads, pointer arguments, interrupt handlers
and OS services such as file access are outside this scalar test.

## Reproduce from the repository root

```sh
cargo build --manifest-path mcpur2/Cargo.toml --locked --offline --release
mcpur2/target/release/mcpur2 --rom mcpur2/evidence/policy-1.rom
mcpur2/target/release/mcpur2 --rom mcpur2/evidence/policy-2.rom
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
```

The isolated checker compares both exact traces using one binary. Both
halt within 34 instructions and exhaust a budget of 33. It detects five
policy mutations. Tests also replace the vector with HALT, attempt a user
event read, tamper with the protected binding and revoke text before LD.
None of these cases can reach a host service.

With the sibling Anka checkout used in [MCPUR2.07](linked-boot.md),
relink and compare both images using
`cargo run --locked --offline --release --example link_boot -- --policy`.

| File | SHA-256 |
| --- | --- |
| policy-1.rom | `750f0749b132d4eaf646355aeadaa072a26498a69dff0cd6ac347e3387b82ea1` |
| policy-2.rom | `9929717ec7bc46637f0bc778702e9fbd62e84e9b9c0e85e47410cf9457dfdc4a` |

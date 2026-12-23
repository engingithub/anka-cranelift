# MCPUR2.16 · Cold boot with Anka's Rust output policy

A single [development ROM](evidence/integrated.rom) runs startup, init,
the scheduler, a console driver and one Rust OS function on MCPUR2.
The [UART output](evidence/integrated.out) is exactly

```text
Anka64
I
K
```

Startup prints the banner. Init prints I before creating either child
and K after reaping both. The machine finishes with R0 equal to 42.
See [ADR 0010](../docs/adr/0010-integrated-console.md) for the event
registers, image layout and authority checks.

## Replay without Anka or a Rust compiler backend

From the repository root, build the standalone emulator once. Its
runtime accepts the ROM alone. With a ready UART, 526 instruction steps
suffice. A budget of 525 stops before HALT.

```sh
cargo build --manifest-path mcpur2/Cargo.toml --offline --locked --release
mcpur2/target/release/mcpur2 --rom --kernel-board --console mcpur2/evidence/integrated.rom --budget 526 2> /tmp/anka-kernel.trace
diff -u mcpur2/evidence/integrated.txt /tmp/anka-kernel.trace
```

## Reading the [trace](evidence/integrated.txt)

| Event | Observable result |
| --- | --- |
| Reset at 0x148 | Startup copies data, zeros BSS, emits the banner and installs the vector. |
| Init TRAP at 0x1c | The linked Rust function approves two bytes. The handler reads the tagged local and emits I and newline. |
| Init TRAP at 0x30 | A count of 4097 exceeds Anka's chunk limit. The handler returns denial before subtraction or UART writes. |
| Init TRAP at 0x44 | A count of 17 passes quota but exceeds the initialized prefix. No byte of the denied payload reaches the UART. |
| Two timer deliveries and four switches | The first child faults on privileged ERET. Init collects 2. Its replacement exits with 40. Init adds both results. |
| Init TRAP at 0x88 | The pointer survived both child lifetimes. The second successful write raises used bytes to 4. Init restores 42, closes its frame and halts. |

## Compiler evidence

The input comes from [Anka application_run.rs](https://github.com/engingithub/anka/blob/e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13/src/anka64/os/application_run.rs#L3-L9).
Compare the [extracted Rust](evidence/output.rs) with [optimized CLIF](evidence/output.clif).
The [emitter](../examples/link_boot/output.rs) produces a 60-byte leaf
with no prologue or NOP. The vector's CALL_PC22 at 0x3c resolves to
0x298. Both unsigned guards precede SUB at 0x2b4. The
[comparison test](src/boot/entry/handoff.rs) runs 48 combinations through
the actual handler and compares the policy result with native Rust.
It records whether SUB ran, including on maximum integer inputs.

A separate [Rust caller](examples/interop/caller.rs) produces [call IR](evidence/caller.clif).
The guest linker rejects a missing callee. With [bump.c](examples/bump.c)
compiled by AnkaCC2, the [35-step ROM trace](evidence/rust-call.txt)
shows 41 becoming 42 across nested calls and a restored SP of 8192.

### Rebuild

The frontend check uses the installed nightly-x86_64-apple-darwin
toolchain at rustc e7d44143a12a526488e4f0c0d7ea8e62a4fe9354 with its
matching rustc-codegen-cranelift component. The build needs sibling
checkout ../anka. Run the drift check first. The builder reads the
recorded CLIF so it can reproduce the link independently of nightly.

```sh
python3 -B scripts/check-output-clif.py
cargo test --offline --locked --example link_boot
cargo run --release --offline --locked --example link_boot -- --integrated
cargo run --release --offline --locked --example link_boot -- --rust-call
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B mcpur2/check-replay.py
```

| Image | SHA-256 |
| --- | --- |
| integrated.rom | de23456345ad5fe27fc46ec7c6c3a12e2aaadc239d687e5cdf6e76fa10ea7d0e |
| rust-call.rom | bee870a7f98e9c287b213cba30c3986a034c3775fefceb44f107e71bcda439bc |

## Regression and scope

A [three-byte test](tests/integrated.rs) caught an initialization bug.
The old stack fill made all 16 local bytes appear initialized. The
corrected profile denies a three-byte read after a two-byte write,
including the first byte. Removing the vector's first save or substituting
an untagged value or spill-cell pointer quarantines the caller.

Only the quota leaf comes from Rust in this boot. Startup, init, handler
and scheduler are guest assembly. The host still builds the images.
General Rust compilation and installed boot remain future work.
[Next](os-boot-plan.md) comes guest storage and persistence across reset.

## Hardware and guest code at console entry

[![Kleis Graph Editor showing the SH03 protected trap entry checks](../docs/images/trap-entry.png)](../docs/Trap-entry.md)

The SH03 model illustrates the entry checks shared by the console and
other services. The CPU saves the event and enters supervisor mode.
Hardware Fabric checks the handler fetch and stack access. After entry,
the kernel runs the linked Rust quota function. Changing that policy
requires a new kernel image and leaves the hardware implementation alone.
The [execution trace](evidence/integrated.txt) records the actual boot.

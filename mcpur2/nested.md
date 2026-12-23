# MCPUR2.12 · Executing compiler-generated calls

The [C source](examples/nested.c) goes through AnkaCC2 stage 3 to AOM v6.
The [builder](../examples/link_boot.rs) uses ankald to resolve the
exported nested function and verifies that both final images retain
the same 340 bytes of [compiled code](evidence/nested.asm). Handwritten
stubs provide reset, user entry and the trap boundary. The emulator runs
the resulting [ROM](evidence/nested.rom) independently of Anka.

| Entry | Work performed | Observation |
| --- | --- | --- |
| Reset at 0x174 | Call nested(39) and check the result before launching | 1, supervisor SP restored to 0x4000 |
| User at 0x154 | Call nested(40), then TRAP 7 | 42, user SP restored to 0x2000 |
| Vector at 0x154 in supervisor text | Save SP, reserve 16 bytes, read the frozen argument, subtract 2, call nested and unwind | 42 is exported through ERET |
| User at 0x160 | HALT | 218 instructions retired |

The [trace](evidence/nested.txt) has 70 reset, 72 user, one vector and
75 service instructions. Identical entry offsets select distinct physical
text banks. Changing only the supervisor subtraction to 3 yields 1 in R0
while all other user registers, flags and stack bytes survive. That test
distinguishes result publication from accidentally preserving the input.

## What the compiler required

The caller uses R0 for argument and result. The compiler also uses
R4, R5 and R10, R13 as FP, R14 as LR and R15 as SP. The 48-byte outer
frame and 32-byte leaf frame spill FP and LR. Temporary pushes bring the
peak compiled stack use to 96 bytes. The IRQ-independent [call contract](../docs/adr/0006-scalar-calls.md)
keeps return authority in the CPU.

The shared path handles MOV, MOVI, ADDI, SUBI, signed checked ADDV, CMP,
CMPI, equality and unconditional branches, CALL, RET and aligned LD/ST
for stack data. ADDV leaves flags unchanged and rejects signed overflow.
There is no new opcode. This is scalar C code. Rust frontend integration,
general data sections, protected pointer frames and init remain open.

## Reproduce

From the repository root, the first three commands need only MCPUR2.
The last two also need the reference checkout in the sibling anka directory.

```sh
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked -- --rom mcpur2/evidence/nested.rom --budget 218
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --all-targets
python3 -B mcpur2/check-cpu.py
cargo test --offline --locked --test mcpur_nested
cargo run --release --offline --locked --example link_boot -- --nested | cmp - mcpur2/evidence/nested.asm
```

ROM SHA-256 is `15258dd2fb58228ae44f0fdf5a65741067e4f9bf39283c3b9d87be9121cc4893`.
The builder compares the ROM before exiting. The isolated checker compares
the exact trace, requires budget exhaustion at 217 and injects eight
faults into the new checks.

The [reference comparison](../tests/mcpur_nested.rs) runs arguments 39,
40 and 41 through the compiled user path. It checks PC, all registers,
flags, return depth and all 4096 stack bytes after each instruction up
to TRAP. Supervisor entry differs deliberately. [Standalone tests](tests/nested.rs)
exercise the integrated return, privilege failures and shared-map limits.
[Decoder tests](src/boot/entry/common.rs) cover bad control targets,
forged LR, stale generations, capacity, overflow and invalid stack ranges.

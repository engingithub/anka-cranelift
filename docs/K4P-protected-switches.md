# K4P · Preempting two protected processes

**[Acceptance level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance)**
for two pre-admitted protected jobs, each with two simultaneous activations
and one outstanding CALL. MCPUR, MCPUR2 and standalone QEMU agreed on
11,410 instruction fetches and 86 timer interrupts across 17 schedules.
Each job recovered its own values and returned to its own caller.
The supervisor observed exit codes 41 and 42 and retired both jobs.

## Why this exercises authority

Both jobs execute the same [user image](evidence/k4p/user.bin) at the
same virtual addresses with distinct stack storage. Each constructs a
caller local in R2:R3. The jobs enter the same callee from different
CALL sites, creating different return authorities. The callee constructs
a second local in R4:R5 and reads through both pointers. While a job is
suspended, the guest supervisor deliberately writes 99 to the three
argument words in its event window. Timer ERET restores the original
bank without importing those words. In particular R2 stays a pointer.

| Job | Caller value | Callee value | CALL offset | Return PC |
| --- | ---: | ---: | ---: | ---: |
| 1 | 41 | 81 | 20 | 24 |
| 2 | 42 | 82 | 28 | 32 |

At timer period 1, 29 interrupts split every non-TRAP user instruction
from its successor. This covers comparison before branch, CALL before
PFRAME, live pointers in both frames, PUNFRAME before RET and return to
the caller. The interrupted job can be waiting for a frame to open or
for a return to complete. Saving only the current depth loses that phase.

After PUNFRAME both jobs retain the caller's authority and lose the
callee's authority. The [reference probe](../scripts/k4p/oracle.rs)
authenticates the pair and checks the eight-byte span against the
allocation's domain and context owner. This distinguishes a stale tag
from usable authority. EXIT occurs with the caller frame live, so the
supervisor must discard that suspended context and its stack.

## Build and execution boundary

* [Source projection](../scripts/k4p/project.py) uses the current Anka
  os.rs scheduler guard and SYS_EXIT declaration. The supervisor is
  specialized to two jobs, timer selection and exit. The
  [generated Rust](evidence/k4p/guest.rs) passes through the pinned
  rustc_codegen_cranelift and [scalar CLIF](evidence/k4p/kernel.clif)
  lowerer. The [user programs](../scripts/k4p/k4p.rs) are assembled with
  Anka's Asm64. Full Kernel compilation remains open.
* Anka parses all three AOM v6 modules. The [module writer](../scripts/c03_2/aom.rs)
  shares one import symbol across the two CALL relocations. Previously it
  emitted duplicate symbols. All six historical C03 modules still match
  their original hashes. Guest ankald links a 1,292-byte
  [supervisor](evidence/k4p/kernel.bin) at 0x4000 and a 424-byte user
  image at zero with 76 code bytes and a v7 frame manifest at offset 80.
  Both CALLs resolve to offset 48. See the [listing](evidence/k4p/user.asm)
  and [SHA-256 manifest](K4P.sha256).
* MCPUR uses separate reference core and Fabric instances for the jobs
  and a supervisor bank. The temporary adapter routes timer delivery,
  selects the guest-requested bank, supplies the event window and calls
  Anka's frame retirement primitive. Anka's own event entry and ERET
  save and restore the register words, flags, tags, activations and
  return authorities. The probe checks those against pre-interrupt state.
* [MCPUR2](../mcpur2/src/boot/entry/protected/linked/switch.rs) and
  QEMU keep the user frame machines private. They check the saved bank
  before consuming the event. Both run the saved binaries directly.
  QEMU's standalone build excludes the Rust execution and kernel bridges.
  The board exposes timer resume and terminal TRAP discard separately.
  The diagnostic shadow copies are emulator checks. An FPGA design can
  use private bank storage and protected ownership and generation checks.

## Evidence and negative controls

The [trace](evidence/k4p/reference.tsv) lists timer period, interrupt
count and fetches. Supervisor entries are virtual PCs. User entries
encode job, PC, live pair mask, frame depth and outstanding return PC.
A zero period disables the timer. The replay verifies instruction words
at each PC, both jobs' protected reads and final retirement.

MCPUR2 and QEMU reject a missing tag, stale stack generation, altered
return PC, altered frame base, changed SP or a foreign bank before
resuming. MCPUR2 additionally checks code revocation, exchanged saved
events and double resume. These are diagnostic mutations of private
state, separate from the unmodified positive images.

From anka-cranelift with the sibling repositories and pinned toolchain, run

```sh
python3 -B scripts/check-k4p.py
shasum -a 256 -c docs/K4P.sha256
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
python3 -B scripts/check-c03.py --aom --verify-port
(cd ../anka-qemu && bash qemu/standalone.sh)
```

## Scope

This verifies one outstanding return per job. Deeper call chains,
pointer spills across preemption, shared physical Fabric contention,
reusable process slots and blocking protected syscalls with result
delivery still need coverage. The K3 service and scalar K4 process
suite remain separate. The next integration step is a protected
blocking call that resumes with authorized scalar results while timer
returns continue to ignore supervisor scratch.

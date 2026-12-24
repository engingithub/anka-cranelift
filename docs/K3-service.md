# K3 · Kernel entry, TRAP and protected write

**[Level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance) for a bounded service path.**
MCPUR, MCPUR2 and standalone QEMU ran the same two linked files in 35 cases.
The successful eight-byte transaction took 313 instructions, emitted
`Anka64!\n`, returned 8, read back the original local through its protected
pointer and retired both frames. Removing the vector entry or the successful
ERET prevented output on both independent machines.

## What was compiled

The input was the existing Anka tree at e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13
including local changes. The [rebuild](../scripts/check-k3.py) pins the
contents of src/anka64/os.rs and os/application_run.rs by SHA-256. It
copies Anka source into a temporary probe before adding test accessors.

The [projection](../scripts/k3/project.py) extracts eight boot predicates,
the protected dispatch selector and SYS_WRITE arm, argument guard, limits
and output_fits. It represents object existence explicitly and substitutes
a volatile event page for hosted objects. The [generated Rust](evidence/k3/guest.rs)
specializes the application quota path and unrolls the copy into eight
staging slots. The guest checks authority before each read and once more
before setting the count. The dispatch default stops the machine in this
profile. Other Anka syscalls remain outside this image.

This is a source projection. Compiling Kernel::boot and the complete
handle_syscall and handle_protected_buffer_write methods directly remains
open. The pinned rustc_codegen_cranelift emits [startup](evidence/k3/startup.clif)
and [vector](evidence/k3/vector.clif) CLIF. A [restricted lowering](../scripts/k3/lower.py)
maps this scalar subset to Asm64 with private scratch slots and ABI
epilogues for launch, HALT and ERET. It bypasses the general register
allocator. The [protected caller](../scripts/k3/k3.rs) is handwritten Anka64.

## Linked bytes and transfer of control

All four AOM v6 modules parse with Anka. Guest ankald links startup and
vector with either entry selection and yields identical bytes. The init
CALL at offset 12 resolves to invoke at 28. Its protected v7 metadata
starts at 48 after 44 code bytes and alignment padding. See the
[disassembly](evidence/k3/guest.asm) and [SHA-256 manifest](K3.sha256).

| File | Bytes | Mapping | Entry |
| --- | ---: | --- | --- |
| [kernel.bin](evidence/k3/kernel.bin) | 1608 | supervisor ROM at 0x4000 | reset 0x4000, vector 0x4198 |
| [init.bin](evidence/k3/init.bin) | 392 | protected user text at 0 | main 0, invoke 28 |

1. Reset checks a supplied descriptor. A successful store to launch
   word 28 switches to the admitted init image. Failed checks halt before user execution.
2. Init constructs a local, stores the payload, calls invoke and executes
   TRAP 0 at PC 32. The protected pair in R2:R3 belongs to the caller.
3. The supervisor sees the saved arguments at 0x5000. Word indices 0–5
   expose R0–R5, 6–8 expose pair kinds and 9 holds prior sink occupancy.
   Hardware supplies full-span checks at 10 and 32–40, byte reads at 11–18,
   staging at 19–26 and a count at 27. Private scratch begins at 48.
4. ERET publishes a validated transaction and resumes at PC 36 with
   the scalar result in R0. A rejected write returns u64::MAX with zero
   output. Execution ends at the root return boundary at PC 24.

## Validation and limits

[Inputs](evidence/k3/cases.txt) give name, descriptor mutation, syscall,
length, reserved R1 and R5, occupancy, revoke-after count, payload and
expected returning result. [MCPUR traces](evidence/k3/reference.tsv) give
name, terminal state (1 returned, 2 boot halt, 3 dispatch halt), result,
output hex and retired PCs. The set covers nine descriptor failures,
lengths 0–8, unknown service, both reserved fields, short storage, MAX_WRITE
and integer overflow boundaries, three quota cases and revocation after
each of eight reads. Revoking after the last byte also suppressed publication.

* MCPUR steps actual TRAP and ERET. The [reference adapter](../scripts/k3/reference.rs)
  models reset handoff, snapshots an authorized span via syscall_read_span
  and drives validity changes. It uses write_syscall_result before ERET to
  put the guest's reply in the saved frame. A separate hosted kernel oracle
  checks the eleven ordinary and reserved-field write cases. The other
  cases test the board contract. The reference snapshot cannot prove live
  revocation under concurrent access.
* [MCPUR2](../mcpur2/src/boot/entry/protected/linked/supervisor.rs) and
  standalone QEMU revalidate live tagged stack storage and publish at ERET.
  Both compare the PC sequence, instruction words, exit and output and
  fault on the two temporary ROM mutations. QEMU checks its build graph,
  link inputs and symbols for the Rust bridge.
* This single-event board has no heap copy, dynamic output allocation,
  asynchronous interrupts, installed login or general scheduler. The
  descriptor and initial arguments come from the harness. K4 needs live
  context selection and a general saved-frame and memory interface.
  The FPGA still needs to implement and validate that interface.

## Reproduce

From anka-cranelift with the sibling source trees and pinned K2 toolchain available, run

```sh
python3 -B scripts/check-k3.py
shasum -a 256 -c docs/K3.sha256
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --test service
(cd ../anka-qemu && bash qemu/standalone.sh)
```

The first command builds into a temporary directory and compares all
twelve saved evidence files. The last two execute the saved images directly.

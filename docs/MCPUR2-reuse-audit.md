# MCPUR2 reuse audit before K4L.3c

**Recommendation. Reuse Anka's CPU and Fabric for Rust execution. Keep
MCPUR2's experimental board contracts and regression images.** Freeze
the overlapping instruction and frame interpreters at their tested scope.
Extending the two-job implementation into a general process engine would
duplicate machinery that already runs the protected program in Anka.

The next integration decision concerns how a guest supervisor invokes that
machinery. This audit changes no emulator, ISA, guest or kernel code.
[Native launch](K4L.3-process-memory.md) remains open.

## What ran

Run `python3 -B scripts/audit-mcpur2-reuse.py` from anka-cranelift.
The [runner](../scripts/audit-mcpur2-reuse.py) stages the existing sibling
`~/git/cee/anka` files, including local Rust edits and untracked source.
It builds a [separate example crate](../verification/reference/mcpur2_reuse.rs)
against the unchanged library in a temporary directory using locked,
offline Cargo. The feature `qemu-frames` exposes frame admission and
observation. The example uses neither `qemu-kernel` nor a hosted Kernel.
No code is appended to Anka's modules.

| Input | Audit snapshot |
|---|---|
| anka-cranelift / anka-qemu | `18d8b46` / `a9f19c3` |
| Anka | `65c193f` plus working changes, including userspace rebuild and uchar tests |
| Staged `src/**/*.rs` digest computed by the runner | `7fc460be931fe1105e7e8efa6ea4e9dbbe6e893b357c24ff53ecf117ec265319` |
| [K4P user.bin](evidence/k4p/user.bin) | 424 bytes, SHA-256 `30db2d5caaaf87fb5a608e7ca7a700f9f61708761af383b488a5045074dd85ab` |

Two Anka64Core instances share **one Fabric**. Each has its own agent,
domain, sealed image and writable stack at the same virtual addresses.
The host supplies test inputs, maps and a one-instruction ERET handler.
At PC 60 each job has written two locals, has R2 and R4 pointer pairs
live and owes a return. Both timer events remain outstanding together.
Resuming the first interrupted job first tests that returns are local
to each context. A global last-in-first-out stack would choose job two.

| Job | Restored return PC | Caller PREAD | Callee PREAD | Final TRAP vector |
|---|---:|---:|---:|---:|
| 1 | 24 | 41 | 81 | 0x4000 |
| 2 | 32 | 42 | 82 | 0x4000 |

The probe checks all register words, return entries, frame depth, tag
mask and privilege across encoded ERET. The guest executes both PREADs,
PUNFRAME, RET and another caller PREAD. This exercises usable authority
beyond observing tags. Execution stops at TRAP before exit handling.
The host chose the interleaving and posted the timers. This establishes
external API reuse only. It exercises neither guest dispatch nor retirement.

**94 selected Anka tests passed, zero failed or ignored.** Coverage includes
interleaved frame owners, shared-stack rejection, tampered headers,
wrong domain, replay, expired allocations, blocked completion, addressing,
stale DMA, physical overruns and placement rollback. The runner prints
each selected test. These are library tests, separate from the two-job probe.

A second run before publication included the local changes in
`os/compiler_retry/service/storage_checks.rs` (Anka Rust digest
`7fe835189152b60b21139fe2e375deffda2c10c9d5bf1f8153261a578c13d881`).
Both jobs and all 94 selected tests reproduced the results above.

## What to reuse and what to keep

Source locations below are relative to Anka's `src/anka64/`. Recheck the
existing working files when they change.

| Responsibility | Existing implementation and disposition |
|---|---|
| Instruction execution | Use `desc.rs`, `isa.rs`, `core.rs::step` and `core/addressing.rs`. Preserve the independent smoke bytes and [scalar CPU](../mcpur2/src/cpu.rs) tests. Retire overlapping decoding from the active path after trace parity. |
| Protected state | Use `pointer_frames`, `core/calls.rs`, `core.rs::enter_event` and `event_return`. Keep an opaque core per context. [Linked](../mcpur2/src/boot/entry/protected/linked.rs) parses a two-frame layout and [Jobs](../mcpur2/src/boot/entry/protected/linked/switch.rs) has two user slots. Preserve those fixtures without generalizing either restriction. |
| Physical memory and authority | Reuse `fabric.rs` objects, sealing, generation, derivation, authorization and commit checks. Reuse `placement.rs::PhysicalPlacementManager` allocation and rollback policy in the OS port. Keep the [resource board](../mcpur2/src/boot/entry/resources.rs) limits, owner checks and externally visible incarnation IDs. |
| Interrupts and boot | Keep ROM loading, machine clock, device routing, UART, reset and experimental supervisor interfaces. Feed pending sources into Anka's delivery machinery. Account for machine-wide pending interrupts when the selected core changes. |
| Migration and restart | Preserve the [Fabric experiments](../mcpur2/src/lib.rs) and [restart tests](../mcpur2/src/restart.rs). Anka's `move_object` changes placement and invalidates pointer cells on relocation. It does not perform the coordinated drain, copy, publication and recovery protocol. Do not enable live relocation on this evidence. |
| Kernel | Compile the existing SPAWN, WAIT, scheduling, authority and cleanup logic for Anka64. Follow `os.rs::prepare_process`, `os/application_entry.rs` and the [hosted traces](K4L.3a-hosted.md). The hosted scheduler calls `core.step` and `resume_from_trap` calls `event_return` directly. Replace these host execution dependencies at the hardware boundary. Keep the guest in charge of launch and collection. |

## Why the CPU alone cannot run K4L.3c today

1. **Admission has a narrower public interface.** In `core.rs:450–480`,
   `admit_frame_image` requires PC zero and excludes literals and statics.
   The actual path in `os.rs:1437–1465` uses crate-private
   `admit_pointer_program` and selects a direct entry or a sealed launcher.
   `core/calls.rs::select_pointer_process_launcher` checks the target,
   signature and startup phase. Writing PC directly would skip that binding.
   The launcher CALL must mint return authority.
2. **The stack and address spaces matter.** [K4L.1](K4L.1-reference.md)
   needs a 16 KiB stack at 0x1000. K4L.3b limits one object to 4096 bytes.
   Four adjacent maps cannot satisfy the single stack mapping checked by
   admission. Provide a sufficiently sized logical object with checked
   backing. Also, the child fetches its launcher at **0x5010**, exactly
   where the supervisor sees port word 2. K4L.3b distinguishes user and
   supervisor accesses. Preserve that distinction for instruction fetch,
   data and handler entry. A global interception of 0x5000–0x5fff is wrong.
3. **ERET restores the current core.** It checks private context identity,
   domain, header and protected state before consuming the event
   (`core.rs:982`). It cannot select another bank by itself. The
   [K4L.3b port](K4L.3b-resources.md) supplies staging, publication,
   selection and pending-read exclusion. Ordinary Anka loads and stores
   resolve via mappings and Fabric. Mapping RAM at the port does not
   implement its commands. The optional `core/dispatch.rs` is a hosted
   developer execution hook. It offers no guest resource controller.
4. **Retirement requires explicit authority.** `write_syscall_result`,
   `retire_all_pointer_frames` and unpublished object rollback are
   crate-private. Dropping a core cannot substitute for retiring scopes in
   shared Fabric. `destroy_object` explicitly leaves RAM unscrubbed.
   `place_object` checks overflow and overlap but does not bound the pool
   to installed RAM. Bound reservations before publication, retain Fabric
   precommit checks, drain outstanding operations and scrub before reuse.

## Follow the shared [HI01–HI07 plan](../mcpur2/os-boot-plan.md#hardware-interface-completeness)

1. Feed these findings into HI01 and HI02. Break each Rust method into
   kernel decisions and hardware-enforced effects. Keep `pub(crate)`
   unchanged. Resolve architectural requirements through HI03 before
   choosing a privileged interface. Anka owns formal acceptance and HI04.
2. Compare the shared-core path with existing K4P, [K4B](K4B.md) and
   K4L.3b traces before retiring an overlapping path. Exercise wrong-owner
   and stale events, capacity failures, pending reads, both meanings of
   0x5010, the full stack and failed admission rollback. Confirm interrupts
   between CALL and PFRAME and between PUNFRAME and RET.
3. For K4L.3c compile the actual kernel launch path. Require guest-derived
   grants, launcher 20496, selected entry 32, first handle zero and exit 42
   under the recorded layout. Preserve K4L.3d concurrency and collection
   and K4L.4 delegation as separate acceptance work.

Anka64 is one product. Fabric is hardware. Rust models it on the host.
Standalone QEMU must execute the same bytes without a Rust bridge, using
its own hardware implementation in `qemu/standalone/target/anka64/`
(`resources.c.inc`, `park.c.inc` and `translate.c`). FPGA must implement
the same observable contract. Counting the same Rust core twice would
lose independent validation. Preserve the existing independent tests
and require bridge-free QEMU evidence before claiming level 5.

# Booting and rebuilding Anka64 under QEMU

## What counts as self-hosting

The target workload is the existing Rust OS and drivers in Anka’s
`src/anka64`. Start with a host cross-compiler, then move compilation into
the running system. Require a build manifest that ties each guest component
to its source, compiler, AOM modules and installed image. Demonstrate a
guest-side change to kernel resource policy after reboot. A host binary
containing the same Rust sources cannot establish guest execution.

A developer boots a disk image in QEMU, edits a source file in the guest, rebuilds the Rust kernel, drivers and userspace, installs the results, reboots and repeats the build. The only host inputs after startup are ordinary device events such as console input. The build succeeds with the host source tree, host compiler, linker, build driver and shared folders unavailable to the VM.

C03.15 established **compiler self-hosting with host orchestration**. The canonical CC2 witness ran in a private QEMU build. CC2_0 compiled the first compiler, and that linked compiler built the second. The two 737,248-byte AOMs matched exactly. Both 470,344-byte linked images matched the independent reference, including their entry and segment geometry. The rebuilt compiler produced a program that exited with 42. That result establishes the compiler fixed point. Booting and rebuilding the whole operating system remains open.

## Current execution path

```text
Host process
  Development driver and Rust bootstrap definition
    Private QEMU machine
      TCG evaluates fresh MOVI instructions
      Anka Rust worker performs fetch, authority checks and writeback
        Scheduler, kernel services and publication
        Guest CC_B, ankapp, CC2 and ankald
    Host observes and compares results against independent Anka
```

The complete C03.15 run used batching. The worker reused validated MOVI results for identical instruction words within a stage and executed the other operations using Anka's Rust implementation. A guest instruction count includes that work. The development harness still selects the next job, provides source bytes and manages publications. The ordinary QEMU application runner can execute linked modules, but the compiler experiment uses a separate instrumented VM.

## System calls without a host bridge

The target is one bootable Anka64 image for QEMU and FPGA machines with
the same architectural and device interfaces. Cranelift compiles the Rust
kernel and drivers into that image. QEMU emulates the CPU, Fabric and
devices. The FPGA implements those mechanisms in hardware. Neither platform
dispatches system calls or runs a host copy of the guest OS.

```text
Application       TRAP                                 resume
                    |                                     ^
CPU                 save event, enter supervisor          | ERET validates
                    |                                     | and restores
Guest kernel        trap vector -> syscall handler -> return to caller
                                      |
Guest kernel                    authority and resource policy
------------------------- hardware interface -------------------------
CPU, Fabric, devices  protected operations, faults, interrupts, I/O
```

1. The application prepares the syscall arguments and executes `TRAP`.
   The CPU saves the return context in a protected event frame, enters
   supervisor mode, masks interrupts and transfers control to the trap vector.
2. The CPU fetches the handler from the guest image. The guest kernel decodes
   the request, checks authority and issues Fabric requests or calls drivers as
   needed. A blocking request may cause the guest scheduler to run another task.
3. When the caller can resume, guest code supplies the result and executes
   `ERET`. The CPU validates and consumes the event frame and restores the
   authorized context. An invalid return faults without consuming the frame.

The reference semantics already exist in Anka's `src/anka64/core.rs` under
`Sem::Trap`, `Sem::Eret` and `event_return`. Today the host scheduler in
`src/anka64/os.rs` can call `handle_syscall` and `resume_from_trap` directly.
The standalone CPU must continue fetching guest instructions at the vector.
Keep the Rust model available for independent comparisons outside the VM.

### Bridge retirement test

- Build the standalone QEMU machine without the development execution
  bridge. Boot a cross-built image from reset without a host job runner.
- Trace a successful syscall and a denied request from user code through
  the guest handler and back. Match handler PCs to the linked kernel.
  Check the result, restored authority and the fault on an invalid `ERET`.
- Change a guest policy, rebuild only the image and observe the changed
  result with the same QEMU binary. A missing guest handler must never
  fall back to host syscall dispatch.
- When the FPGA is available, boot the identical image on the matching
  hardware profile. Record the image hash and compare guest-visible results.

Bridge retirement can be demonstrated with a cross-built image. OS
self-hosting additionally requires the guest rebuild and reboot below.

## Target execution path

```text
Host QEMU
  Anka64 CPU, hardware Fabric, RAM, interrupts, timer, UART and block device
=================== architectural interface ===================
Guest
  Boot ROM and loader
    Rust kernel, memory management, scheduler, traps and drivers
      Filesystem, executable admission and process services
        Shell, build driver, ankapp, ankacc, ankald and editor
          Native applications and eventually rustc
```

Fabric is hardware. The Rust reference implementation combines hardware
modeling with decisions made by the hosted OS. Extract the kernel policy
and privileged requests for the guest. Keep enforcement in the machine,
including for supervisor access. Changing the kernel can change resource
policy without changing the Fabric implementation. Check both sides
against the same architectural contract.

QEMU can implement hardware in Rust or C, and complex instructions can use TCG helpers. The decisive test is who makes each decision. A guest instruction must cause a defined machine operation or architectural fault. QEMU should not need to know which program is the compiler, when a build stage ends or which executable should run next.

| QEMU hardware mechanism | Guest policy and service |
|---|---|
| Check Fabric permissions, object identity, bounds and generation | Allocate objects, issue or revoke grants and manage lifetimes |
| Enforce pointer authority, protected frames, calls, returns and code sealing | Validate executable policy, request mappings and choose admitted code |
| Record precise faults and deliver interrupts | Handle exceptions, schedule tasks and save or restore contexts |
| Enter supervisor mode on TRAP and resume through ERET | Dispatch system calls and decide whether each request is allowed |
| Expose timer, UART, block I/O and optional network devices | Supply drivers, files, process I/O and networking |
| Expose reset state and the initial authority specified by the machine contract | Verify and load the installed kernel and start the first guest process |

Before extending the ISA, inventory existing privileged operations and specify the missing ones. For each, define operands, authority, atomicity, fault ordering and observable state. Compare privileged instructions and memory-mapped control registers where a mechanism is missing. Keep the Rust interpreter as an independent oracle. Verify register values, pointer tags, memory effects, fault location and unchanged state after failed operations.

The [Rust system audit](Rust-system-audit.md) traces the current HALT gate,
protected syscall results and the first guest handler test.

## Delivery sequence

The [native kernel roadmap](../mcpur2/os-boot-plan.md#native-kernel-delivery)
sets delivery order. Start with [the actual Rust kernel](Native-kernel-audit.md)
and R1, port SH01–SH06 to MCPUR2, then boot those same bytes on QEMU.
Resume C03.16 and SH07 once those services run in the guest. The rows
below give acceptance criteria for each area.

| Milestone | Implementation | Evidence required to close |
|---|---|---|
| SH01 | Document every host call used by the VM. Assign it to hardware, firmware, kernel, userspace or test observation. Specify reset, privilege and Fabric interfaces. | Each operation has a guest-visible contract, ownership, a failure case and a test. Resolve any missing privileged API with Anka before implementing it in QEMU. |
| SH02 | Define the standalone machine, reset PC, initial privileges and grants, memory map, ROM, image format, interrupt vectors, UART and timer. | Reset executes guest ROM, prints through the UART and services a timer interrupt without the development job runner. |
| SH03 | Load a minimal guest kernel. Set up memory, supervisor stack, exception vectors, Fabric resources and the first user context. | The kernel reaches userspace and handles a deliberate fault. An invalid kernel image fails before entry. |
| SH04 | Move scheduling, context switches, memory policy, process launch, exit, wait and syscall dispatch into the guest. Run the QEMU bridge retirement test. | Two isolated processes run with preemption. Trap return preserves authority. Stale grants and invalid pointers fault without corrupting another process. |
| SH05 | Add a virtual block device, guest driver, filesystem, directories and durable installation. | A guest-created source and executable survive a cold restart. A stale or changed artifact is rejected. A filename alone grants no execution rights. |
| SH06 | Move linked-image verification, admission, sealing, placement and entry binding to authorized guest services. | The guest validates the current AOM and frame formats, resolves imports with guest ankald and starts the exact published image. Wrong types, entry, metadata or authority fail before dispatch. |
| C03.16 | Give a guest driver one immutable source bundle and a provisioned toolchain. Let it launch tools, transfer sealed artifacts, collect exits and enforce quotas. | In one VM, compile two files, link and run them, then repeat the CC2 build. No host file handoff or host choice of the next job. A missing import, malformed module or exhausted budget cannot launch old output. |
| SH07 | Provide a shell, editor, headers, build driver and native tools with process I/O. | From the console, edit a program, preprocess, compile, link and run it from guest files. Diagnostics are visible after a failed build. |
| SH08 | Rebuild CC2 with the installed guest tools using the same immutable source across generations. | Both AOMs and linked images match, including geometry. Distinct sealed publications are verified and the rebuilt compiler builds a fresh program. Repeat after reboot. |
| SH09 | Rebuild the Rust kernel, drivers, libraries and userspace. Install the new system from inside the guest with a recoverable prior boot image. | Boot the guest-built system, identify the running artifacts, rebuild again and demonstrate recovery from a bad installation. |
| SH10 | Document the trusted seed, pinned source, build environment and reproducibility checks. | A clean VM independently reproduces the system from the stated seed. Account for any differences. No host build services participate after initial provisioning. |

The [SH02 kernel authority contract](Kernel-authority.md) specifies the
entry resources required before admitting user execution. Its conditional
proof leaves the standalone boot acceptance test above open.

The [SH03 atomic entry design](Trap-entry.md) refines that contract through
the first supervisor fetch and store. Its Petri net covers the handoff to
service and two emergency exits. Guest boot and ERET still need implementation.

The [SH04 return design](Trap-return.md) checks the saved caller and active
kernel separately. The reference CPU can pop the event before a revoked
continuation faults on fetch. The proposed profile revalidates before
publication. Guest scheduling and bridge retirement remain open.

The [development methodology](Self-hosting-methodology.md) defines evidence
levels and the first reset-to-return acceptance test before SH05.

### Kernel strategy

Cross-compile existing Rust system components from the beginning. Small C
or assembly boot fixtures can exercise reset and privilege transitions.
SH09 and SH10 require rebuilding the actual Rust OS and drivers.
Keep the interpreter as the reference for observing guest behavior.

The C build uses ankapp and AnkaCC. The Rust build uses rustc and the
Anka64 Cranelift backend. Both paths converge at AOM, ankald and authorized
image admission. The current baseline is AOM v6 and protected frame manifest v7. Keep them separate and preserve rights, type evidence and exact entry binding across storage and reload. Development ingress cannot stand in for enrolled boot.

## Rust milestones

The [Rust roadmap](Rust-native-roadmap.md) breaks these goals into
compiler and platform work. [RS03.1](RS03.1.md) develops the general
backend shared by the host cross-compiler and the eventual guest compiler.

| Milestone | Goal | Acceptance |
|---|---|---|
| R1 | Host rustc with rustc_codegen_cranelift and direct protected Anka64 AOM emission | A real Rust caller and C callee link with guest ankald and execute. Check ABI, relocations, pointer lifetimes and compact code. Start with `no_std`. |
| R2 | Cross-build a pinned rustc and backend for the guest, with a matching sysroot | Guest rustc reads new Rust source, emits AOM, invokes the guest linker and runs the program. Inventory and supply required core, alloc, compiler builtins, std, storage, process, threading and memory services. |
| R3 | Rebuild rustc inside Anka64 | Guest rustc₀ builds rustc₁, which builds rustc₂. Run the compiler regression suite and compare bootstrap artifacts under a documented reproducibility policy. |

R1 precedes C03.16. Extend R1 from a
real Anka Rust function to bootable kernel components and drivers. R2 supplies
the guest Rust toolchain needed by SH09. R3 verifies compiler self-hosting
separately from the OS rebuild.

## Final demonstration

The commands below illustrate the desired interfaces. The current `anka64-test` machine and its development launcher do not provide this disk-boot workflow.

```sh
qemu-system-anka64 -machine anka64 -m 2G -drive file=anka64.img -nographic
```

Inside the guest, the intended workflow is

```sh
build kernel
build userspace
install system
reboot
```

After reboot, check the running kernel and driver identities and repeat the system build with host source mounts and build helpers disabled. Retain the console log, source identities, build commands, artifact hashes, negative tests and the first divergence on any failure.

# From MCPUR2.10 to a self-hosted Anka64 OS

Proposed sequence for the standalone Rust emulator. The first target is
**a cold boot into a guest kernel that starts init, services a console
request and recovers from a failed child**. The final target is a guest
that rebuilds, installs and boots its own Rust system twice from source.

## Full native kernel acceptance

The target is Anka's full kernel and drivers executing as native
Anka64 instructions. Fabric is hardware. MCPUR2 and QEMU emulate it,
and the FPGA implements it in logic. Guest builds include the code that
requests Fabric operations. The emulators and FPGA design have their own
builds and stay outside the guest OS image. Cross-compiling a complete kernel on the host is a
distinct milestone before rebuilding it inside Anka64. Neither a working
console nor a guest compiler fixed point demonstrates kernel completeness.

After .16, keep the compiler work on the critical path alongside the
device milestones. Use the integrated boot as a regression test while
replacing the fixture in stages.

1. Compile a protected Rust caller that passes a real buffer through
   TRAP. Replace the fixed frame PCs and slot-specific instruction
   restrictions with validated image metadata and common ISA execution.
2. Move the console service, syscall dispatch, process creation, wait,
   scheduling, allocation and teardown into cross-compiled Anka modules.
   Keep a ledger of each source module, AOM export, call site, remaining
   host dependency and differential check. Retain assembly where the
   architecture requires it, such as reset and register-save stubs.
3. Remove assumptions about init, child entry points, syscall numbers
   and specific kernel layouts from the general emulator path. The CPU
   and hardware Fabric still enforce bounds, tags, privilege, protected
   return and transaction retirement. Kernel policy runs in the guest.
4. Boot the linked kernel with no host OS service callbacks. Exercise
   real drivers, storage, installed boot authority, user sessions and
   application faults. Require each service to fail when its guest code
   is removed. Repeat on QEMU and FPGA against the same machine contract.

## Starting point

At [13d1f89](https://github.com/engingithub/anka-cranelift/commit/13d1f89)
the [policy](guest-policy.md) and [preemption](processes.md) ROMs demonstrate
different parts of the path. One changes a scalar syscall decision. The
other switches fixed contexts twice and halts with 42. Neither starts init.

| Current dependency | What must change |
| --- | --- |
| [ROM reset and entry](src/boot/entry/rom.rs) and [install_peer](src/boot/entry/process.rs) construct the runnable pair and private banks. | Reset supplies bounded boot resources. Guest code chooses, creates and retires processes through checked hardware operations. |
| [CPU](src/cpu.rs), [reset](src/boot/entry/rom.rs), [entry](src/boot/entry.rs) and [service](src/boot/entry/eret.rs) implement different instruction subsets. | Execute ordinary compiled code consistently in each permitted mode. Keep privileged effects explicit. |
| [Boot builder](../examples/link_boot.rs) constructs scalar AOMs and links ahead of reset. | Compile real Rust, then move application linking, validation and publication into the guest. |
| Anka reference at 10fc2d4, under src/anka64, uses os.rs functions classify_halt, handle_syscall and resume_from_trap. | Use them as comparison points. MCPUR2 must never call them to run a guest. Record the working-tree diff when pinning the reference, as the checkout has local changes. |

Rust on the host continues to emulate CPU, protected state, Fabric checks,
timers and devices. It may load a reset image, attach opaque storage,
transport console bytes and observe execution. Guest firmware and kernel
own policy, allocation, scheduling, drivers and recovery. No scripted host
choice of the next process or build step. Preserve ROM1 and ROM2 as tests.

## Boot authority · required for an installed system

MCPUR2.11–.16 use a development ROM with explicit test grants. Keep that
profile separate from installed boot. A successful init trace cannot
certify enrollment or give the development ROM production credentials.

[Development and test authority](../docs/K4B.md#where-the-original-authority-comes-from)
must also be explicit. Keep host ingress, exact-generation execution,
input, socket and frame permissions separate. Record which initial domains
and grants a trusted fixture supplies. Before general launch, test missing
permissions and stale generations on the native path.

Keycloak runs as an externally managed identity provider. Anka64 uses
the service for sign-in and enrollment. Neither firmware nor the kernel
starts or hosts Keycloak. The AC110 Python administration helper belongs
to the disposable host lab and stays outside the boot image.

Preserve Anka's three distinct decisions across the port.

1. **Initial enrollment (IE110/SU116).** Keycloak authenticates the person.
   A diagnostic login alone leaves the machine unenrolled. Setup handoff
   requires fresh sign-in, separate local permission, machine identity,
   exact provider publication and private confirmation. An offline receipt
   or uncertain publication cannot complete enrollment.
2. **Each installed boot (HB117).** Check current machine authorization
   for the selected installation and image. Reserve and consume a distinct
   attempt before launching that workload, including after restart. An
   ordinary reboot does not require another interactive Keycloak login.
3. **User sessions (SM149).** Apply session authority separately. Machine
   boot permission alone must never establish a logged-in user session.

[MCPUR2.13](handoff.md) records the proposed boundary in [ADR 0007](../docs/adr/0007-development-handoff.md). The installed system still needs a trusted pre-boot environment. Identify which
components can execute before authorization. Record who supplies protected
credentials, trusted time, networking and persistent attempt state.
Keep the split between external services, firmware and guest software
explicit. The emulator must never manufacture approval.

At **.17–.18**, test recovery after interrupted consumption, replay,
mismatched images, unavailable authority and revocation. Fail closed
before unauthorized launch. Before accepting **K5**, reproduce the hosted
sequence on MCPUR2 with a separate test installation. Enroll once, boot
twice with different consumed attempts, then revoke the machine grant and
verify denial. Require current authorization even for fallback images.
Keep the existing revoked hosted acceptance installation untouched.

Reference contracts in the sibling Anka checkout are
`KEYCLOAK_DEPLOYMENT.md`, `INSTALLATION_ENROLLMENT.md`, `SETUP.md`,
`src/anka64/hosted_boot.rs` and `docs/SESSION_AUTHORITY_RUNTIME.md`.
The hosted evidence is a comparison target. Native acceptance remains open.

## First increment · an observable boot

### MCPUR2.11 · Console from reset

1. Inventory the launch device, protected event registers and existing
   address windows. Compare with Anka's console interface. Write an ADR
   fixing the access mechanism, address or selector, width, reset state,
   privilege, readiness and full-queue behavior before assigning numbers.
2. Model a bounded transmit FIFO with deterministic draining. Keep the
   byte sink outside the CPU. Separate console output from diagnostic
   traces. Start with polling and defer receive interrupts.
3. Extend the boot builder with a supervisor program that prints a
   versioned marker before entering user mode. Run a timer interrupt
   and print a second marker from its guest handler. Trace every byte
   to a retired guest instruction and the owning domain.
4. Require identical output in an isolated offline build. Change only
   the ROM and observe the changed byte. Test a full FIFO followed by
   drain, invalid accesses, unauthorized user writes, reset with pending
   data and bounded termination when the sink never drains. No duplicate
   output or unauthorized side effects. Replay all earlier ROMs.

This is the first task because a UART provides an independent observation
of guest execution throughout bring-up. A boot banner alone closes only
the console test. It does not establish kernel startup.

### MCPUR2.12–.16 · From fixtures to a running kernel

| ID | Work | Acceptance test |
| --- | --- | --- |
| .12 | Extract the actual instruction and ABI requirements from a small linked handler and user caller. Share ordinary execution across reset, service and user paths. Add required branches, calls, returns, stack and data operations incrementally. | Run a nested call with spills, branches and stack restoration. Compare common instructions with MCPUR. Reject illegal mode, bad targets, overflowed ranges and unsupported instructions before mutation. |
| .13 | Specify a versioned boot handoff. Give firmware a physical memory description, reserved ranges, device grants and sealed kernel and init images. Guest startup initializes writable data, zeroes BSS, establishes the supervisor stack and installs the vector before enabling interrupts. | Cold boot twice from differently dirtied RAM. Observe identical initialized state and a real interrupt. Reject overlapping regions, stale authority, bad entry and malformed image before transfer. |
| [.14](guest-fabric.md) | Define the guest interface to hardware Fabric for bounded allocation, mapping, sealing, revocation and release. Implement tagged pointer and protected frame behavior required by the ABI. Keep physical bounds and authority checks in hardware. | Guest code creates an isolated address space from boot grants. Verify pointer spills and reloads across a trap. Reject forged, stale and out-of-bounds pointers, writable executable aliases and reuse with outstanding pins. |
| [.15](guest-schedule.md) | Replace the preinstalled pair on the new path. Guest kernel builds init and a child, maintains a run queue, requests preemption, handles exit and wait, and reclaims resources. Keep protected return validation in hardware. | Exercise three process lifetimes with slot reuse. Reject an old completion after reuse. A bad child faults, init receives status and another runnable process progresses. Change guest scheduling policy with the same emulator. |
| [.16](integrated.md) | Boot one integrated kernel with the compiled Rust policy below. Init uses TRAP for console I/O. The kernel validates the caller's buffer and quota, emits bytes via the driver and returns through ERET. | From reset observe a banner, init output, denied output with no bytes leaked, timer switches, failed child, successful wait and a second request from init. Remove the handler and require failure. Run without the Anka checkout or host syscall helpers. |

Before .14 and .15, extend the SH03/SH04 and FM models for changing
bindings, failed allocation, teardown and slot reuse. Check invalidation
between validation and publication, exhaustion and delayed completions.
Record bounds, fairness and counterexamples. A process fault may be
delivered to a trusted handler only while its entry resources remain
valid. A broken supervisor return must still quarantine. Keep live
relocation disabled until its separate migration obligations are met.

## Compiler work starts alongside .11

[MCPUR2.16](integrated.md) exercises R1b's scalar output policy and a
fixed Rust-to-C call through an external consumer of rustc-generated
CLIF. R1a remains open for general protected Rust compilation. The
pointer checks in this boot exercise guest assembly and hardware.

- **R1a** Pin rustc, rustc_codegen_cranelift, the target ABI and the
  matching Anka AOM and frame revisions. Compile a real no_std Rust
  function through the frontend directly to protected AOM. Capture
  source, IR, opcodes, imports and relocations to drive .12. A hand-built
  IR fixture remains a regression test.
- **R1b** Compile Anka's os/application_run.rs function output_fits
  with its pinned constants. Compare against the source at zero, quota,
  quota plus one, excessive chunk, used above quota and maximum integer
  values. Link with ankald and execute in the .16 syscall path. Verify
  the subtraction is guarded. Include the Rust-to-C call and protected
  pointer tests required by [R1](../docs/Anka64-self-hosting.md#delivery-sequence).
- **R1c** Cross-compile the kernel one service at a time, including
  the code that requests hardware Fabric operations. Inventory allocation, panic, builtins, synchronization and
  I/O dependencies. Keep assembly for documented entry stubs. Account
  for every remaining host dependency before claiming a Rust OS boot.

## Native kernel delivery

**MCPUR2.19 is the native Anka kernel port.** The [source and compiler
audit](../docs/Native-kernel-audit.md) starts K1. Use existing ROMs for
regression coverage. Add machine support when an actual kernel path
requires it. Track source, emitted AOM, linked symbol, guest execution
and outstanding dependencies separately. A host build closes only the
frontend question for the inspected bodies.

### Hardware Interface Completeness

Follow the shared plan in `~/git/cee/anka/docs/HARDWARE_INTERFACE_COMPLETENESS.md`
and its mapping to MCPUR-01–07 in `docs/DEVELOPMENT_METHODOLOGY.md` in Anka.
GNU nano remains Anka's immediate milestone. Hosted Rust development and
regression testing continue alongside independent research here.

- **HI01** pins the Anka revision, local source changes and effective
  configuration. Inventory direct and indirect calls, field mutations,
  boot, callbacks, failures and cleanup using the upstream evidence fields.
  Record what MCPUR implements and how native instructions can reach it
  separately. Keep Rust visibility restrictions unchanged.
- **[HI02](../docs/HI02.md)** separates trusted startup and kernel policy
  from hardware enforcement and identifies
  missing operations. Reconcile against current Anka after nano. K4L.3b's
  command port remains experimental. Defer interface selection through HI03.
- **HI03–HI04** belong in Anka, which owns the Kleis contracts, ISA,
  Fabric semantics and authoritative MCPUR implementation.
- **HI05** includes K4L.3c. Native acceptance requires guest-controlled
  admission, execution, interruption, resumption and retirement of at least
  two isolated processes using documented interfaces without host Rust
  kernel calls. **HI06** requires independent QEMU conformance on the same
  binaries. **HI07** requires separate FPGA evidence.

The artifact levels below measure execution of particular binaries.
Passing them for a research fixture cannot establish HI05 or HI06.

### Native binary acceptance

Every native kernel compilation milestone requires levels 1–4. Record the
highest verified level for each artifact. Keep cross-machine validation
open until the same image passes on every claimed platform.

| Level | Required evidence | K2 encoder and predicate |
| --- | --- | --- |
| 1 | Validate AOM structure, typed symbols, code and protected metadata against the current Anka definitions. | Passed |
| 2 | Link with ankald. Record the entry point, layout, relocations and image digest. | Passed |
| 3 | Execute the linked code on Anka's reference CPU (MCPUR). Compare valid results with the source implementation and check faults. | Passed |
| 4 | Execute the same linked image independently on MCPUR2. Check instruction bytes, outputs, protected accesses, call return and frame retirement. | Passed |
| 5 | Execute that image on anka-qemu with the host execution and kernel bridges disabled. | Passed |
| 6 | Repeat on the FPGA implementing the same machine profile. | Future |

Pin the source revision and local changes, AOM digest and linked bytes.
Reuse the saved image at each execution level without recompiling, patching
instructions or substituting a host implementation. Record ordinary linker
relocations separately from machine execution. A new binary starts a new
validation record. Exercise valid inputs, boundaries and rejection paths.
A passing function test establishes only the tested interface and machine
profile. Keep OS boot and self-hosting as separate milestones.

The [K2 encoder](../docs/K2-wait-result.md#standalone-qemu-replay) and
[runnable predicate](../docs/K2-scheduler.md) have passed level 5.
The latter consumes a guest snapshot. Live scheduler integration remains
part of K4. [K3](../docs/K3-service.md) passed level 5 for the bounded boot,
TRAP, protected write and ERET path. It uses a source projection and
an eight-byte event interface. Direct compilation of the full kernel
methods and a general service interface remain open.

[K4 process and memory management](../docs/K4-processes.md) reached
level 5 for two scalar contexts with timer preemption and one grant.
[K4P](../docs/K4P-protected-switches.md) also passed level 5 for protected
timer switches between two pre-admitted jobs with one outstanding CALL
each. [K4B](../docs/K4B.md) passed level 5 for a protected ordered WAIT,
delegated POST and revocation during a wait. K4 remains open for deeper
stacks, general blocking services, configurable process
tables, general launch, full IPC, protected heap and asynchronous teardown.

[K4L launch audit and implementation plan](../docs/K4L-launch-audit.md)
starts with the existing scalar launch supervisor and its explicit layout.
Trace root grants, SPAWN, first child fetch, WAIT and reclamation before
porting delegation. [K4L.1](../docs/K4L.1-reference.md) captured those
hosted checkpoints. [K4L.2](../docs/K4L.2-launch.md) exercises guest
construction and retirement of one reusable protected slot on both machines.
Follow the [K4L.3 audit and revised sequence](../docs/K4L.3-process-memory.md).
[K4L.3a](../docs/K4L.3a-hosted.md) captured two concurrent children and
deferred cleanup in the hosted kernel. [K4L.3b](../docs/K4L.3b-resources.md) verifies the scalar resource
interface. The [MCPUR2 reuse audit](../docs/MCPUR2-reuse-audit.md) verifies
Anka's protected event machinery on one shared Fabric. Before native
launch, resolve trusted admission and retirement, the 16 KiB stack and
the distinct child and supervisor meanings of 0x5010.
Integrate protected contexts and port SPAWN and WAIT with preemption
and reclamation. Keep the single-child runner as a separate policy.

### Delivery steps

**We should reuse the existing OS logic throughout this effort.** Compile
the current Anka kernel and services from `~/git/cee/anka`. Keep process
creation, scheduling, WAIT, delegation and cleanup decisions in guest
software. When a host dependency blocks compilation, isolate that dependency
and verify the port against the original code. Record any divergence.
MCPUR2 and QEMU implement the hardware operations the kernel needs.

| Step | Required result |
| --- | --- |
| K1 · Source and ABI | Map the actual boot, trap, scheduler, device and authority paths. Record the runtime and hardware interfaces each needs. Pin the target layout and protected calling convention. |
| K2 · R1a | Compile Anka’s actual wait-result encoder and its enum through rustc_codegen_cranelift directly to protected AOM. Link with ankald and verify reference handling and both return values. Continue with the runnable predicate on guest process state. |
| K3 · Entry and service | Compile boot checks, trap dispatch and protected write from shared Anka source. Enter via TRAP and return via ERET. Require the compiled service to produce output and preserve failure atomicity. |
| K4 · Process and memory | Move context selection, timers, launch, wait, IPC, allocation, revocation and teardown to guest kernel code. Remove fixture-specific frame, address and dispatch assumptions. |
| K5 · Installed system | Complete the remaining service inventory, drivers, storage, image admission and installed authority with external Keycloak integration. Boot init from reset without host OS services. Record the signed-off machine profile and hashes. |
| MCPUR2.20 · QEMU | Boot the identical firmware and OS artifacts on anka-qemu with the kernel bridge disabled. Compare boot, trap, fault, storage and authority traces. Demonstrate that removing a guest service removes the behavior. Pass the [interactive terminal test](../docs/Interactive-QEMU.md) in one boot. |

The [console prototype](shell.md) provides early device evidence.
Guest shell launch and return to the prompt belong in MCPUR2.20.
SH07 adds the guest-controlled build loop after MCPUR2.20. Retain FPGA compatibility at the hardware interface throughout.

### Earlier experiments and later system rebuilds

The .17 and .18 experiments cover part of K5. Their outstanding work
belongs in the native port. The remaining rows follow the QEMU boot.

| Delivery | Existing roadmap | Required demonstration |
| --- | --- | --- |
| [.17](storage.md) | SH05 | Guest block driver and filesystem persist source and binaries across cold reset. Test short I/O, full storage and interrupted updates. |
| [.18](admission.md) | SH06 | Guest ankald and loader validate, seal and launch the exact published image. Reject stale, mistyped or half-written artifacts. Replace the provisioned init path with verified loading. |
| [SH07](shell.md) | SH07, C03.16 | Console input, shell, files, process I/O and build driver compile, link and run two source files. A failed build cannot run old output. No host file exchange. |
| Guest CC2 | SH08 | Repeat the CC2 fixed point in the guest after reboot. Compare AOMs, linked geometry and fresh program results. Measure peak memory, instructions and storage. |
| Guest rustc | R2 | Provision a cross-built guest rustc, backend and sysroot. Compile fresh Rust inside Anka64 and execute it. Budget resources from measurements and fill missing runtime services. |
| System rebuild | SH09–SH10 | Rebuild the Rust kernel, drivers and userspace in the guest. Install, reboot, identify the running build and repeat. Recover a prior image after a broken update. Reproduce from the documented seed in a clean machine. |

Plan the R2 dependency and resource audit during R1c. CC2 is a useful
end-to-end rehearsal and cannot establish Rust self-hosting. R3 adds
a compiler rebuilding itself after the system rebuild works.

The [.18 BA155 probe](ba155.md) executes a marked stack byte read and
write. Before general string workloads, extend checked accesses to the
remaining storage classes and implement the native TC134 fallback. Carry
the [attribute and Fabric contract](ba155-fpga.md) into the FPGA design.

The [.18 experiment](admission.md) runs guest ankald on a firmware-pinned
release. General SH06 still requires guest publication and recovery under
installed authority. The driver must reject stale output after failed builds.

The [.17 experiment](storage.md) covers startup persistence for a fixed
directory. Continue SH05 with runtime access, ordinary file scopes,
directories and installation recovery. Reuse AnkaCC’s existing TC134
string and TC145 stdio implementations as the native kernel acquires
their protected services. Keep these services outside device emulation.

## Evidence and promotion

For each milestone record the machine profile, source revisions, artifact
hashes, link map, command, instruction budget, guest trace, negative test
and remaining host actions. Keep the standalone build independent and run
reference comparisons separately. Track deliberate deviations in ADRs.
Use the [evidence levels](../docs/Self-hosting-methodology.md) per feature.
MCPUR2 can supply L3. Replay the same sealed image on standalone QEMU
without its bridge for L4 and on FPGA for L5. Neither blocks local work.

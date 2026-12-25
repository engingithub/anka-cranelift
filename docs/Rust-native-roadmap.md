# RS01–RS08 · Rust development on Anka64

**Proposal.** Run rustc and AnkaCC as guest applications under the same
native Anka64 kernel. A developer should be able to edit, compile and run
both languages during one session on standalone QEMU. This extends the
[self-hosting goal](Anka64-self-hosting.md). It leaves nano as the immediate
Anka milestone and the [HI01–HI07 sequence](../mcpur2/os-boot-plan.md#hardware-interface-completeness)
in charge of hardware contracts.

## Platform design

Use **Xous as the architectural reference** for service boundaries and
**Motor OS as an implementation reference** for runtime integration.
Give Anka64 its own Rust platform abstraction layer (PAL), with native
authority and lifecycle semantics. The [toolchain investigation](HI02-anka64-std.md)
records differences between installed Rust versions. Inspect each
subsystem selector in the pinned library when porting.

| Rust API | Anka64 foundation to evaluate |
| --- | --- |
| `std::fs` | Ordinary files, directories and FM150 metadata |
| `std::io` | Protected streams and TC145 I/O |
| `std::process` | Process lifecycle, parent-local handles and NE147 events |
| `std::net` | Native socket and networking services |
| `std::time` | Clock services, including monotonic and wall-clock semantics |
| `std::alloc` | Protected allocation and reclamation |
| `std::thread` | Scheduling plus new thread and thread-local storage contracts |
| `std::sync` | Synchronization and memory ordering contracts still required |
| `std::env` | Process launch configuration and argument delivery |

These are candidates for reuse. Each requires API and native execution
tests. Route `Command::spawn()` to the native launch service without
requiring fork/exec emulation. The protected caller needs an authorized
route to that service and a defined way to wait. Have `File` encapsulate
protected file authority. Define duplication, transfer and close in terms
of the rights and lifetime of that authority. Keep any POSIX compatibility
adapters in userspace.

## Contracts before lowering

Review the following in Anka with Kleis, especially where Rust assumes
a conventional flat address space.

- Define the representation and provenance of references and raw pointers,
  including aliasing, pointer casts and pointer-to-integer round trips.
  An integer alone cannot create authority.
- Specify `usize`, address arithmetic, bounds and alignment. Define how
  slices carry lengths and trait objects carry vtable metadata.
- Specify ownership transfer, allocation, deallocation and stale references.
- Establish atomic operations, synchronization and memory ordering.
- Specify aggregate layout and alignment, calls, returns, saved registers
  and spills that preserve protected pointer metadata.

Pin rustc, matching library sources and the Cranelift integration. Use a
custom target description for layout and ABI selection and the Anka64
backend for actual code generation. Plan for nightly Cargo `-Z build-std`
during bring-up. Record source, AOM and linked image hashes for execution
on the reference machine and standalone QEMU.

## Proposed milestones

| Phase | Objective |
| --- | --- |
| RS01 | Specify the Rust target and Anka64 ABI contracts. [RS01.2](RS01.md) passes scalar foreign ABI and core metadata tests. Protected pointer layout remains open. |
| RS02 | Emit native AOM for a `core` consumer and execute it on Anka64. [Scalar execution](RS02.md) passes on standalone QEMU and MCPUR2. |
| RS03 | [Protected allocation](RS03.md) passes failure, free, scrub and reuse tests for a Rust u64 consumer. |
| RS04 | Implement the [Anka64 PAL](Anka64-pal.md) incrementally. [Xous abort](Xous-abort.md), [protected stdout writes](Xous-stdout.md), [Motor PAL](Motor-pal.md) and [unsupported fallbacks](Unsupported-pal.md). |
| RS05 | Cross-compile and run ordinary Rust applications. |
| RS06 | Cross-compile and boot the native Anka64 kernel. |
| RS07 | Run rustc as a native guest application and execute its output. |
| RS08 | Run Cargo and the full Rust development workflow in the guest. |

Bounded native kernel work can proceed alongside RS01–RS05. Keep CPU
execution and Fabric enforcement in the machine. The kernel supplies
process policy, and guest services supply the platform APIs.

## Compiler checkpoint after RS03

The [RS01 compiler](RS01.md) now uses a [private Wasmtime backend](RS02.md)
to emit native AOM for scalar Rust functions that consume target core
metadata. [RS02.1](RS02.md#rs021--shared-borrow-across-a-call) also
preserves a shared u64 reference across a call and typed stack spill.
Standalone QEMU and MCPUR2 agree on 14 returns and seven borrow faults.
[RS03](RS03.md) uses the pinned alloc crate and a supervisor to allocate
and release protected memory. Both machines agree on 12 heap runs and
six fault controls. The [RS04 guest](Anka64-pal.md) executes a Rust write and exit through
one supervisor using host type checking and specialized lowering.

Before widening this subset, review mutable references, slice layout,
ownership and lifetimes with Anka and Kleis. Extend the heap path to varying
layouts and reallocation, then test Box and Vec including drop and
allocation failure. The compiler itself still runs on the host.

## Desired guest session

```text
anka> nano hello.rs
anka> rustc hello.rs
anka> hello
Hello from Anka64!

anka> nano hello.c
anka> ankacc hello.c
anka> hello
Hello from Anka64!
```

For acceptance, verify each compiler produced the executable subsequently
launched. Exclude host compilers, host kernel callbacks and shared build
directories. The full self-hosting milestone also requires guest rebuild,
installation and reboot.

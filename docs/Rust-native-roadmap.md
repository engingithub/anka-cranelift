# RS01–RS08 · Rust development on Anka64

**Proposal.** Run rustc and AnkaCC as guest applications under the same
native Anka64 kernel. A developer should be able to edit, compile and run
both languages during one session on standalone QEMU. This extends the
[self-hosting goal](Anka64-self-hosting.md). It leaves nano as the immediate
Anka milestone and the [HI01–HI07 sequence](../mcpur2/os-boot-plan.md#hardware-interface-completeness)
in charge of hardware contracts.

## Compiler direction

**[RS03.1 · General Anka64 code generation](RS03.1.md) is in progress.**
Compile ordinary Rust crates through one backend. Use the existing Rust
implementations of collections and the compiler itself. When a crate
fails, identify the missing operation, ABI rule, object format feature,
runtime primitive or OS service and fix it at that layer.

A host compiler targeting Anka64 produces guest programs. To run rustc
inside Anka64, cross-build rustc itself with Anka64 as its execution
host, a backend that runs there and a matching target sysroot. Prove the
guest compiler can compile and link fresh source before attempting the
[compiler bootstrap](Anka64-self-hosting.md#rust-milestones).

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
| RS03.1 | [Generalize the backend](RS03.1.md) from instruction lowering through multi-function AOM and crate linkage. Build native `core`, compiler builtins and `alloc`. |
| RS04 | Integrate target `std` with the general backend. Implement the [Anka64 PAL](Anka64-pal.md) incrementally. [Xous abort](Xous-abort.md), [protected stdout writes](Xous-stdout.md), [Motor PAL](Motor-pal.md) and [unsupported fallbacks](Unsupported-pal.md). |
| RS05 | Cross-compile ordinary Rust applications against the target sysroot and run identical images on standalone QEMU and MCPUR2. |
| RS06 | Cross-compile and boot the native Anka64 kernel. |
| RS07 | Cross-build rustc and its backend for execution on Anka64. Run guest rustc, link with guest ankald and execute the output. |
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

The compiler still runs on the host. The pinned libraries have target
metadata and encoded MIR. The backend emits selected consumers and
recognizes specific control flow. Full native library builds remain open.

[Cargo library emission](RS03.1.md#first-backend-changes) works for
the supported subset. A separate consumer calls a protected-reference
helper from a two-function rlib on standalone QEMU and MCPUR2.
The [integer ABI](RS03.1.md#integer-scalar-abi) supports concrete
integer signatures through 64 bits. [Shared byte slices and direct
calls](RS03.1.md#protected-slices-and-direct-calls) now run on Anka64Core.
[Integer operations and control flow](RS03.1.md#integer-operations-and-control-flow)
pass the earlier comparison and addition cases. [High-half products
and protected data](RS03.1.md#high-half-products-and-protected-data)
now cover checked multiplication, static byte slices and hidden caller
locations. [Compiler-generated panic imports and traps](RS03.1.md#compiler-generated-panic-imports-and-traps)
pass checked multiplication and abort tests on Anka64Core.
[Integer pairs and incoming caller locations](RS03.1.md#integer-pairs-and-incoming-caller-locations)
now pass mixed-width calls, tagged enum returns and protected
`#[track_caller]` forwarding.
[Protected strings, slice returns and 128-bit rotation](RS03.1.md#protected-strings-slice-returns-and-128-bit-rotation)
and [signed high multiplication and wide addition](RS03.1.md#signed-high-multiplication-and-wide-addition)
pass on Anka64Core. [Protected Option results and wrapping multiplication](RS03.1.md#protected-option-results-and-wrapping-multiplication)
and [overflow tuples and wide subtraction](RS03.1.md#overflow-tuples-and-wide-subtraction)
cover the optimized and non-inlined paths for checked addition.
[Checked multiplication and leading zeros](RS03.1.md#checked-multiplication-and-leading-zeros)
and [single-register aggregate returns and trailing zeros](RS03.1.md#single-register-aggregate-returns-and-trailing-zeros)
pass on Anka64Core. [NonZero and software floating point](RS03.1.md#nonzero-and-software-floating-point)
cover integer niches, binary16/32/64/128 transport and integer-to-float
casts using the baseline integer ISA. [FP02](RS03.1.md#fp02-bit-operations-classification-and-comparisons)
adds sign operations, classification and comparisons for all four formats.
The [floating-point roadmap](Floating-point-roadmap.md) tracks shared
software arithmetic and the AnkaCC ABI. The standalone probes reach
`u8::is_ascii_digit` and an
address-taken 16-byte local in `pow::<f128>`. Extend protected byte
references and local storage, then check runtime helper dependencies.
Confirm the next [guest build](RS03.1.md#guest-cross-build) diagnostics with
`bash scripts/build-rustc-anka64.sh --guest` after each change.

Retain the earlier probes as regressions. Variable-sized allocation
and reallocation remain runtime work. Use unmodified `Box` and `Vec` to
verify layout, growth, failure and drop once the backend supports them.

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

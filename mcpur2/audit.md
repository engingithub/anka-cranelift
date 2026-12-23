# MCPUR2.01 · CPU dependencies and responsibility boundaries

**Revised decision** Build an independent host Rust emulator. This audit
describes how the reference CPU works and identifies dependencies to
separate. The earlier proposal to build a private copy of the entire
Anka crate is superseded by the [machine boundary](README.md#machine-boundary).

This review covers the path from a CPU instruction through synchronous
entry, interrupt delivery, scalar return and memory authority. It uses
[Anka b1c0b09](https://github.com/engingithub/anka/tree/b1c0b0960b8675c2728938b4ea2dfa175a15183f/src/anka64).
Paths below are relative to that revision's `src/anka64`. The inspected
working tree also contains unrelated userspace work. The reviewed paths
matched the revision. This audit is scoped to the first machine experiment,
with no claim of a complete transitive dependency or host-call inventory.

## The execution boundary

[core.rs](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/core.rs#L1100)
provides a useful seam. `step` fetches and executes one instruction through
Fabric. `run` repeats it within a budget. Neither drives timer ticks or
interrupt arbitration. The constructor starts in user mode at PC zero
with an empty map, interrupts enabled and protected context disabled.
That is a fixture initializer. A standalone reset contract is still needed.

[os.rs](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/os.rs#L2587)
checks pending interrupts before fetch. On delivery it marks the core
halted and calls a host handler. After a committed instruction it ticks
devices. A supervisor HALT at the vector leads through `classify_halt` and
can dispatch `handle_syscall`. The host can call `resume_from_trap`
directly. The optional `qemu-kernel` dispatch driver adds another execution
path. Exclude this driver and the hosted process loop from standalone runs.

The [new probes](../tests/mcpur_boundary.rs) use the public legacy core,
sealed text and a single domain. The harness sets mappings and vectors.

| Probe | Observed outcome | Consequence |
| --- | --- | --- |
| TRAP at 0, HALT at vector 8 | Supervisor halted at 8 with a syscall frame returning to 4 | HALT itself performs no syscall. A missing guest handler must fail the run |
| Timer posted before TRAP at 0, explicit delivery to ERET at 12 | Timer saved PC 0. ERET resumed at 0. Executing TRAP then saved PC 4 | The CPU can fetch a guest interrupt handler. Preserve the distinction between interrupted PC and syscall continuation |

For the first standalone loop, arbitrate once per eligible instruction
boundary, fetch at the selected PC, tick devices after commitment and
latch new pending bits. Preserve the reference rule that a faulting
instruction earns no tick. Report unexpected HALT, timeout or fault with
the last PC and event. Never call the host scheduler to recover.

## Dependency and ownership decisions

| Current dependency | Standalone owner and contract | Failure test |
| --- | --- | --- |
| `desc.rs`, `isa.rs`, `state.rs`, `core.rs` | CPU implements decode, registers, flags, privilege and instruction commitment. Reuse the existing executor | Compare an invalid instruction and ordinary ALU flags against MCPUR |
| `core/addressing.rs`, `fabric.rs` | CPU and memory hardware check full spans, permissions, generations, placement and transaction commit. Guest software chooses mappings within delegated authority | Reject a fetch straddling adjacent mappings and a revoked grant |
| `pointer_frames.rs`, `scoped_pointers/`, `core/calls.rs`, `fabric/local_frames.rs` | Preserve pointer tags, lifetimes, protected stack ownership and return authority under CPU enforcement. Guest ABI supplies valid frame descriptions | Reject a stale pointer and a stack owned by another domain |
| `core.rs` private event stack and register images | CPU reserves protected storage, binds the event, changes banks and validates return. Firmware establishes trusted vector, map, stack and initial grants | Exhaust storage, invalidate vector, substitute caller or replay ERET |
| `core/stdio.rs`, `core/strings.rs`, `core/structures.rs`, syscall image helpers | Guest services choose outputs. CPU enforces allowed result lanes and pointer provenance. Defer typed exports in the first scalar fixture | Reject unauthorized lanes and attempts to return a pointer as raw authority |
| `fabric.rs` timer, `os.rs` device ticking and interrupt handlers | Machine advances virtual devices. CPU masks and delivers events. Guest drivers acknowledge devices and the guest scheduler chooses the next process | Post while masked and verify delivery after ERET |
| `os.rs` process creation, syscall gate, wait, exit and resumption | Firmware starts the kernel. Guest kernel manages processes, resource policy, service dispatch and context selection | Run with no vector handler and require failure without host fallback |
| `core/dispatch.rs`, developer runners and observation | Test harness provisions the image before reset, bounds execution and observes architectural traces | Change guest policy with the emulator fixed. Reject results produced by a host callback |

## Constraints on the standalone emulator

1. **Own protected state inside the emulator.** The reference CPU keeps
   saved images, pointer pairs and context identities private. Preserve
   that encapsulation in MCPUR-2. A wrapper around the public reference
   API cannot implement the required bank switch by itself.
2. **Switch all relevant bindings together.** The [SH02 audit](../docs/Kernel-authority.md)
   and [entry probes](../tests/trap_entry.rs) show why inherited SP and a
   domain-only switch fail. Include the map, stack, CPU agent binding,
   scopes, frame state and return authority. In particular,
   [Fabric authorization](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1076)
   checks the registered CPU agent's domain for protected stacks.
3. **Validate before consumption.** `protected_syscall_image`,
   `native_syscall_identity` and `event_return` assume the same domain.
   Adapt them together. `authorize` is read-only but does not establish
   full physical backing or the complete precommit conditions. A standalone
   return needs side-effect-free validation against the saved caller and a
   final check synchronized with publication. Preserve normal fetch checks.
4. **Separate construction policy.** [Fabric::from_parts](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L145)
   reads compiler, preprocessing, structure, locale and stdio settings.
   Invalid settings can abort initialization. Preserve existing behavior for
   equivalence testing. Before standalone reset, specify explicit machine
   resources and test that unrelated host compiler settings cannot change boot.
5. **Define guest access to syscall state.** A clean kernel bank needs a
   way to obtain the cause and approved arguments and publish a scalar
   result. Today's Rust helpers alone cannot serve guest instructions.
   Decide between a protected event window and privileged operations before
   freezing the guest ABI. Require supervisor mode, exact event binding and
   revocation on return. Do not expose a writable saved frame.

## Reproduce

From the repository root, with the sibling Anka checkout and cached Cargo dependencies, run

```sh
python3 -B mcpur2/audit.py
python3 -B mcpur2/test_audit.py
cargo test --locked --test mcpur_boundary --test trap_entry --test trap_return
```

The [drift check](audit.py) compares selected crate, CPU, memory, hosted
dispatch and policy paths to the pinned Git revision. Exit 0 means those
paths match, 1 lists changes for review, and 2 indicates setup failure.
It includes non-ignored untracked files within those paths. Changes to
unrelated userspace sources do not block this check. Review differences
before updating the baseline. Matching bytes alone establish no behavioral
equivalence.

## Handoff to MCPUR2.02

Create a host-native crate and a bounded fetch/decode/execute loop.
Run a small hand-encoded guest fixture to HALT and check the register
result, PC and termination reason. Test invalid fetches and instruction
budget exhaustion. State exactly which instructions the first build
supports. Verify the crate builds in isolation with no Anka checkout.

Keep the reference probes above for MCPUR2.03 comparisons. The standalone
test suite exercises hardware behavior and requires no upstream application
fixtures or guest compiler.

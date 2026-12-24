# K4L.2 · Guest-controlled protected launch

The supervisor can now construct a protected context on MCPUR2 and on
standalone QEMU. A single boot launches, traps and retires two successive
occupants of one slot. The second launch tries the previous occupant's
grant and context IDs before using its own. Both attempts fail.

## What ran

Both machines fetched the same [1,364-byte supervisor](evidence/k4l2/launch.bin)
and the unchanged [424-byte K4P user image](evidence/k4p/user.bin).
The [diagnostic source](../scripts/k4l_launch_rom.py) uses scalar Anka64
loads, stores, comparisons and branches. It reads IDs from the controller.
An unexpected command result branches into an illegal instruction.
Each child begins with a fresh stack, zero arguments, no tags and no
return authority. The zero input takes the CALL at 28, enters the leaf at
48, returns to 32 and traps at 36. The supervisor consumes the trap and
retires the context. HALT requires all domains to be gone.

The [567-fetch trace](evidence/k4l2/launch.trace) records 537 supervisor
offsets and 30 protected fetches. Protected records give the slot, PC,
pointer mask, frame depth and return target in that order. We captured
the trace from standalone TCG and checked it against MCPUR2. Each replay
also checks the instruction word against the original image. These are
hardware regression tests. An independent hosted reference for this
diagnostic does not exist.

## Experimental supervisor port

This is a board interface using ordinary instructions. It adds no ISA
opcode. Only supervisor code can access the page at 0x5000. Each index
is an eight-byte word. The board boots with one immutable object and one
root. A handle only has meaning within that controller's boot lifetime.
The root port supplies authority. Knowing an integer in user mode grants
no access to the port.

| Words | Meaning |
| --- | --- |
| 76–80 | Read-only root ID, image object ID, generation, code size and total size. This boot uses root 1, object 0 and generation 1. |
| 65–68 | Required root, object, generation and current domain. Use domain zero to allocate. |
| 69–71 | Object offset, extent length and permissions. |
| 72–74 | Grant or context handle, virtual address and entry offset. |
| 64, 75 | Write the command to 64. Read the result from 75. Zero indicates rejection, one indicates success, larger values are fresh IDs. |

| Command | Effect |
| --- | --- |
| 1 | Allocate a domain when the slot is empty. |
| 2 | Derive one of the root's two exact grants once per domain. |
| 3 | Install the matching grant once at its identity address. |
| 4 | Stage a private context after both mappings exist. Entry must be zero. |
| 5 | Publish that context once. |
| 6 | Dispatch the published context once. A trap restarts the supervisor at offset zero. |
| 7 | Validate and consume the parked trap, discard the private machine and invalidate the domain. |
| 8 | Abort an unpublished construction, including staged state. |

The two parent extents are RX [0,76) and READ [80,424). Bytes 76–79
are alignment padding. The second mapping supplies the v7 frame metadata
to hardware. User code gets no general data-load path to the metadata.
Only these fixed extents are supported, so a pair of installed bits
suffices to represent the mappings. Staging materializes the checked code
and layouts from the sealed image. The child cannot change either.
The monotonic ID counter survives retirement and stops at exhaustion.
A rejected command preserves the construction for correction or abort.
Legacy selectors, timer configuration, result and descriptor writes fault.

## Reproduction

From anka-cranelift with the sibling anka-qemu tree present, run

```sh
python3 scripts/k4l_launch_rom.py
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -Bu mcpur2/check-cpu.py
bash ../anka-qemu/qemu/standalone.sh
```

The [Rust checks](../mcpur2/tests/k4l.rs) and QEMU's qemu/check_k4l.py
also attempt ten forbidden port writes before any user fetch. The CPU
checker removes ten launch guards in separate temporary builds. Each
mutation must fail the guest launch test. Additional Rust tests exercise
malformed images, staged abort and ID exhaustion.

## Remaining distance to an interactive OS

This first profile has one immutable image, one supervisor and one
reusable slot. It checks mismatched owner and generation fields. It does
not exercise two competing supervisors or live replacement of an object.
It cannot yet place the [K4L.1](K4L.1-reference.md) control object and
child at independent guest addresses, run the scalar parent and protected
child concurrently or enter the callable payload through its launcher.
There is no native SPAWN or WAIT acceptance claim here.

Follow the [K4L.3 process and memory audit](K4L.3-process-memory.md).
Use the captured layout as a test of a [general machine interface](Interactive-QEMU.md#system-architecture-decision).
Keep the scalar supervisor, launcher CALL, entry 32, WAIT pair and reclaim
observable. Application choice belongs to the guest shell and kernel.
QEMU should eventually supply terminal input and devices while the
running guest resolves and launches commands across repeated prompts.

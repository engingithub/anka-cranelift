# K4L.3a · Two live children in the existing Anka kernel

**Anka already implements these OS operations.** Its Rust kernel creates
domains, checks descriptors, derives grants, schedules processes, services
WAIT and reclaims children. The new work records what those operations
must do when the kernel itself runs as Anka64 instructions. The [audit](K4L.3-process-memory.md)
identifies the corresponding source functions.

## What executed

The [guest test](../verification/reference/k4l/concurrent.rs) combines
Anka's P82 two-child pattern with P84b1 layout and descriptor helpers.
It is compiled inside a temporary copy of the current Anka tests. The
guest parent executes SEAL, SPAWN, WAIT and EXIT through TRAP. The guest
children yield, read data, exit or fault. The hosted scheduler and Rust
trap handler do the actual OS work. Observation hooks record their state.

The test starts from P84b's developer setup. It uses scalar guest programs
and two separately sealed code objects. This preserves coverage of the
general kernel beyond the one-child application runner. It does not test
a protected caller issuing SPAWN, a shell, installed authority, hardware
timer interrupts or native kernel execution. K4L.1 remains the separate
protected callable entry reference.

| Trace | Quantum / round budget | RAM / child stack | First child to finish | Parent collects | Fetches |
| --- | --- | --- | --- | --- | ---: |
| [Slow A](evidence/k4l3a/slow-a.trace) | 64 / 128 | 8 MiB / 4 KiB | B exits 22 | A then B | 164 |
| [Slow B](evidence/k4l3a/slow-b.trace) | 4 / 192 | 4 MiB / 8 KiB | A exits 11 | B then A | 149 |
| [Fault B](evidence/k4l3a/fault-b.trace) | 8 / 128 | 4 MiB / 4 KiB | B incurs ProtectionFault | A then B | 165 |

The [driver](../scripts/check-k4l3a.py) supplies each test's policy. Check
the RAM size on Fabric, quantum and round budget at Kernel::run, quantum
at every process turn and stack sizes in the resulting maps and physical
extents. These are explicit test inputs for the general scheduler. The
bounded application and compiler runner configuration files do not drive
these cases.

## Observations to preserve

1. An overlapping code and stack request returns all ones. The object,
   domain and extent counters are identical at the next request. The first
   valid handle is zero. The second is one. Both children are Running
   simultaneously with separate domains. Both have stack address 98304,
   backed by disjoint physical extents. A has a READ grant for the data
   object at virtual 81920 and reads 11. B lacks that grant and mapping.
2. The slower child's WAIT blocks. The earlier finisher remains a zombie
   with resources until collection. Both are zombies at the first reap
   request. The second WAIT collects immediately. Fault B produces the
   pair (2, 0) while A still returns (0, 11). The parent survives.
3. A third launch reuses process slot 1 at generation 1. The new handle is
   4294967296. Replaying zero returns (all ones, 0) without consuming the
   new handle. The new child returns 11. Reused stack and trap extents
   have fresh object IDs. In Slow B the reused physical extents came from
   slot 2, demonstrating that process identity cannot follow placement.
4. Object and domain totals rise from 5 and 1 to 9 and 3 and return to
   5 and 1. Two stack extents and two trap extents remain cached. The
   allocator high-water mark stays fixed on the third launch. The parent
   ends as a zombie with its fixture objects. This is child reclamation,
   not teardown of the entire machine. The scalar fixture has zero registered
   Fabric agents even though the cores have agent IDs. Do not infer
   protected-agent registration from these counts.

The [NE147 trace](evidence/k4l3a/settlement.trace) is a separate observation
of the existing `ne147_wait_collection_is_deferred_until_service_settlement`
test. It constructs an event in the hosted test harness. After forced death
the parent remains blocked, the handle uncollected and the child a zombie.
Only after the service settles its operation does WAIT return (3, 0),
restore user PC 132 and release the slot. Its three synthetic domains have
no process-owned stack or trap objects. Keep this eligibility rule distinct
from an ordinary zombie waiting for its parent.

## Compiler implications

The [host CLIF inventory](K4L.3a-CLIF.md) verified 26 selected functions
at both IR stages with the patched Cranelift reader. The extended launch
function alone has 508 optimized blocks and 329 direct call sites.
`handle_spawn` has 31 blocks and 18 calls. `handle_wait` has 44 and 35.
Start by tracing how the source passes references, aggregate returns,
checked lengths and errors through those calls. The extended function
uses a hidden result pointer on the host. Preserve Rust type information
when defining the Anka ABI. Host offsets and integer arguments cannot
supply pointer authority.

The inventory flags families outside [K4 scalar lowering](../kernel/k3/lower.py),
including calls, branch tables, symbol references, integer conversions,
multiplication and high-half multiplication. Families inside that list of
supported operations still have type, offset and control-flow restrictions.
The report is a static screen of selected host bodies. Question marks are
unresolved names. Indirect and transitive calls need separate review.
The full host dump produced 9,626 filename-length diagnostics. All selected
bodies were present. No native AOM or level 5 result is claimed here.

## Reproduction and next work

```sh
python3 -B scripts/check-k4l3a.py
python3 -B scripts/check-k4l.py
python3 -B scripts/audit-native-kernel.py --launch --check-c03
```

The [checker](../verification/reference/k4l/verify_concurrent.py) verifies
semantics before comparing all four traces and [source hashes](evidence/k4l3a/upstream.sha256).
Eleven negative checks per guest schedule remove records and require the
semantic checks to fail. Use `--record PATH` with a new directory to
review drift separately. FETCH records use domain, PC and instruction
word. RESUME records contain slot, R0, R1 and event depth just before
the hosted event return. Match these semantic checkpoints across machines.
A native kernel will execute extra handler instructions.

**K4L.3b** should specify machine operations for independently sized
context, map, object and domain capacity. Test checked reservation,
private staging, activation, suspension, abort and retirement under resource
pressure. Keep the scheduling, WAIT and settlement decisions in the
existing kernel. Use these traces as comparison data when porting that
code in K4L.3c and K4L.3d.

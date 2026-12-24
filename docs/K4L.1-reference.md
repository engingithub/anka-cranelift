# K4L.1 · Hosted process launch reference

**Ten cases reproduced.** Anka's existing development supervisor launched
the TC123 protected callable and collected 42 at both scheduling quanta.
The [audit](K4L-launch-audit.md) explains which authority permits each step.
This is a reference for the next native port. MCPUR executed guest
instructions while the existing Rust kernel supplied OS services. There is
no new native acceptance level, installed boot or Keycloak sign-in here.

## What the native port must preserve

**Handle zero occurred both on success and on a protected admission fault.**
The two successful schedules each recorded 12 child fetches and WAIT
returned (0, 42). All eight denial and fault cases recorded zero child
fetches. In the [size mismatch](evidence/k4l/mismatched-size.trace), the
kernel recorded the child's protection fault before returning the handle.
WAIT then returned (2, 0). In contrast, [missing code RX](evidence/k4l/no-rx.trace)
produced no handle and WAIT returned (MAX, 0).

For K4L.2, compare the order of derivation, child publication, first fetch,
WAIT and reclamation. Allow scheduling to change when the parent blocks.
Require the same ownership, entry address, result and cleanup in either order.

## What ran

[The driver](../scripts/check-k4l.py) copies the current local Anka source
and supporting inputs to a temporary directory. It records [source hashes](evidence/k4l/upstream.sha256)
before applying [observation hooks and controlled input changes](../verification/reference/k4l/instrument.py).
The added [test](../verification/reference/k4l/reference.rs) calls TC123's existing
`image()` and `placed()`, registers the published artifact and invokes
`run_registered_c_application_with_config`. The runner selects callable
entry and uses its normal development path. This case uses the application
heap with a cleanup worker and the development profile outside the restricted C2 realm.
The runner's ordinary dispatch limits still apply.

The existing TC123 test constructs its linked-image fixture in memory.
It includes the original padding and two frame entries. This run does not
compile Rust to AOM or invoke ankald to produce the child. The four files
below are the inputs and launcher bytes for later comparison.

| Captured bytes | Role |
| --- | --- |
| [supervisor.bin](evidence/k4l/supervisor.bin) · 80 | Scalar supervisor at zero. The TRAPs at offsets 40, 56 and 76 request SPAWN, WAIT and EXIT. |
| [control.bin](evidence/k4l/control.bin) · 64 | Eight little-endian words at parent address 4096. Artifact address, code size, literal start and five layout words. |
| [child.bin](evidence/k4l/child.bin) · 184 | Parent address 8192. Object 0 generation 1. RX covers bytes 0–63 and READ covers 64–183. Entry 0 would return 99. The selected entry at 32 returns 42. |
| [launcher.bin](evidence/k4l/launcher.bin) · 16 | The child starts at trap base 20480 plus 16. CALL establishes the return authority. After RET the remaining instructions pass the result to EXIT. |

## Checkpoints for native execution

The [default trace](evidence/k4l/callable.trace) and [quantum-one trace](evidence/k4l/single-step.trace)
each contain 35 successful instruction fetches, including 12 in the child.
FETCH records domain, decimal PC and hexadecimal instruction. Domain is
essential because parent and child both map code at zero.

1. Parent slot 0 generation 0 receives RX code, READ literals and READ
   control. SPAWN R1–R8 are `[8192,64,64,0,0,0,0,4120]`. R8 points 24 bytes
   into the control object, so this exercises the extended layout path.
2. Fabric derives two distinct capabilities into domain 2. Child slot 2
   generation 0 gets its own stack at 4096 of size 16384. The first
   lifecycle handle in the parent is **zero**. Neither the child key nor
   the handle should be hardcoded in a general implementation.
3. At the default quantum of 50000 the parent blocks before any child
   fetch. At quantum 1 the child starts before the parent reaches WAIT.
   Both paths execute the launcher at 20496, then the selected frame at 32.
4. The child exits with 42. WAIT collects tag 0 and detail 42. The child
   slot becomes free at generation 1. Init then exits and is reclaimed.
   Every case leaves zero Fabric domains and restores the initial placement
   allocation count. These checks do not prove all resources are leak-free.

## Denial and fault cases

Each case starts with a fresh publication. Only the named input changes.
The driver compares the complete trace and binary files on every replay.

| Case | Observed boundary | Child fetches |
| --- | --- | ---: |
| [No execution permission](evidence/k4l/no-exec.trace) | Runner refuses before preparation | 0 |
| [Revoked generation](evidence/k4l/stale.trace) | Registry resolution rejects the stale publication | 0 |
| [Interior entry 4](evidence/k4l/bad-entry.trace) | Entry selection rejects the non-frame entry before boot | 0 |
| [No control READ](evidence/k4l/no-control.trace) | Supervisor faults at PC 4 on its first data load, before SPAWN | 0 |
| [No code RX](evidence/k4l/no-rx.trace) | SPAWN rejects construction, WAIT reports MAX and 0 | 0 |
| [No literal READ](evidence/k4l/no-read.trace) | Same rejection despite valid code RX | 0 |
| [Reserved layout word 1](evidence/k4l/bad-layout.trace) | Extended descriptor validation rejects construction | 0 |
| [Size mismatch](evidence/k4l/mismatched-size.trace) | The descriptor requests 60 code bytes against a binding of 64. Derivation succeeds, protected admission fails, handle 0 is issued and WAIT collects ProtectionFault (2, 0) | 0 |

The last case is why a handle or the supervisor's own exit detail cannot
serve as a success test. Both a rejected spawn and a faulted child can leave
the supervisor exiting with zero. Preserve the WAIT tag and first fetch.

## Reproduce

From anka-cranelift with the sibling Anka tree and cached Cargo dependencies

```sh
python3 -B scripts/check-k4l.py
python3 -B verification/reference/k4l/test_verify.py
shasum -a 256 -c docs/K4L.1.sha256
```

The checker rebuilds the hosted capture, verifies instruction words against
the binaries and compares all 15 files. Seven independent trace corruptions
exercise the verifier in temporary copies. Review source drift before
replacing recorded evidence.

**Next is K4L.2.** Specify and implement the CPU and Fabric operations for
the [planned native boundary](K4L-launch-audit.md#implementation-plan-pending-review).
The hosted HALT at each trap vector marks Rust intervention. A native run
must replace those interventions with guest handling and ERET. Compare
user-visible checkpoints across the two paths while recording the additional
guest kernel instructions separately.

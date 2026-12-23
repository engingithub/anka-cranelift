# Fabric migration proof plan

**Status** The [bounded control checks](migration-verification.md) and
[FM10 contract and race checks](object-migration.md) are available.
[FM11 admission and drain](migration-admission.md) has a first bounded
result. The [credit and isolation experiment](migration-recovery.md)
checks bounded recovery. The [FM12 publication net](migration-publish.md)
checks one drained handoff. The [FM13 contention and composition
report](migration-contention.md) covers finite batches and repeated
two-mover starvation checks. [FM14.01](migration-invariants.md) defines
the initial state and successor relation. [FM14.02](migration-invariants.md#fm1402--exclusive-ownership-and-physical-extent-safety)
proves exclusive extent ownership for that profile. [FM14.03](migration-invariants.md#fm1403--admission-pin-identity-and-retirement)
checks gate closure, binding stability and per-port retirement.
[FM14.04](migration-invariants.md#fm1404--copy-fidelity-and-protected-metadata)
proves copy fidelity for the single-cell profile. [FM14.05](migration-invariants.md#fm1405--identity-rights-and-guest-addresses)
checks lifetime scoping, grant revocation and guest address preservation.
[FM14.06](migration-invariants.md#fm1406--recovery-ownership-and-outcome-uniqueness)
checks recovery ownership and unique outcomes for the single-object profile.
[FM15](migration-progress.md) checks bounded conditional progress.
[FM15.01–07](teardown.md) extend the bounded checks to pre-close
retirement, service and the publication race. The [hardware responsibility
map](hardware-contracts.md) identifies the proposed owners and assumptions.
Larger configurations, hardware guarantees and FM16 evidence remain open.

## What evidence would justify enabling migration?

We need three separate results. Define the machine profile and allowed
environment behavior before making any of these claims.

| Claim | Required evidence | Counterexample |
| --- | --- | --- |
| Safety | Every observable access fits a serial history with a single authoritative binding per object. Every failure preserves isolation, valid data and metadata. This must hold even if a device never responds. | A delayed write reaches recycled storage |
| Internal deadlock freedom | For every reachable unfinished state, either a protocol action can make progress or the only missing event is an explicitly identified external response. Show the responder does not depend on a resource held by the waiter. | The mover holds the only queue credit needed for DMA retirement |
| Conditional completion | Under specified fairness and response guarantees every admitted move eventually commits or aborts with exactly one notification. Check each request individually. | One mover retries forever while another completes repeatedly |

A timeout leaves custody unchanged. With neither eventual device retirement
nor an independent isolation fence, a safe design can quarantine indefinitely.
Report that as a loss of availability. Show unrelated objects can still make
progress. Never classify quarantine as a successful terminal to obtain a
zero-deadlock result.

## FM10 · Define the state and the contract first

Extend the [state projections](../theories/fabric_migration_state.kleis) and their negative witnesses.
Specify a single ordinary RAM object, two disjoint candidate extents and
one unrelated object. Separate lifetime generation, placement version,
and request and migration identities. Include finite widths and exhaustion.
Define the following state explicitly.

- The allocator's ownership, reservation, quarantine and free sets, plus
  the authoritative Fabric binding and invalidation acknowledgements.
- Each accepted operation's identity, requester, span, permissions, captured
  version and outstanding effects. Count queued, posted and partial transfers.
- An arbitrary byte and a protected cell, including pointer metadata and
  initialization state. Model aliases and metadata crossing copy chunks.
- The migration phase, source and private candidate, copy progress, gate,
  credits, fences, cleanup owner and acknowledgement history.

Define atomic events shared by every proof. Close admission atomically with
collecting holders. Define the copy baseline **after** all admitted writes
retire. Publication is the instant the binding and allocator decision switch
together. Before publication an abort preserves the source including those
writes. Afterwards recovery must finish forward or contain the object.
Reopening and old storage reuse require their own explicit preconditions.

Resolve how revocation orders against a move. Test revocation before close,
during copy, at publication and after publication. A move must never revive
a revoked grant. Specify reset scope, which buffers are pinned, failure codes
and whether a move may be refused if resources are unavailable.

**First proof obligation.** For every admitted write racing closure, either
the write retires before the copy baseline and is included in it, or it has
no later effect on the old binding. A newly arriving request cannot enter
between the holder census and closing the gate. Deliberately split those
steps and require a shortest failing trace.

## FM11–FM13 · Build three complementary Petri nets

Use the [SH04 net](../theories/graph-editor/trap_return.kleis) as a file
format example. Save these under `theories/graph-editor/`. Use separate
tokens for resources that can be held simultaneously. One token moving
between phase names would conceal the wait dependencies we need to test.

| Net | Initial experiment | Required adverse schedules |
| --- | --- | --- |
| FM11 · `migration_admission.kleis` | One open gate, CPU and DMA idle, one source owner and one free destination. A mover competes with both requesters. | Both pin orders, simultaneous close and submit serialized both ways, no space, failed drain, duplicate retire, cancellation and late completion |
| FM12 · `migration_publish.kleis` | Begin at the drained handoff with both extents reserved. Include copy engine, metadata, authorization, invalidation recipients and scrubber. | Partial copy, stale grant, version exhaustion, copy timeout, late fence, delayed invalidation, rollback and failure after publish |
| FM13 · `migration_contention.kleis` | Two objects, two movers, a shared destination pool, a copy engine, finite queue credits and an independent recovery path. | Competing reservations, resource-order inversion, lost completion credit, reset, unavailable device and repeated migrations with delayed acknowledgements |

Use one-safe complementary places for idle/busy resources in the first
instances. Check that each resource has exactly one owner, no extent is
free and reserved simultaneously, and no two moves share a destination.
Record the separate success, refusal, abort, external wait and quarantine
markings before adding any editor observation sink.

Compose the nets by synchronizing shared events, including reserve, drain,
publish, cancel, invalidate and release. Verify the composition separately.
A local progress argument fails if another component can withhold its
assumed resource. Include a deliberately faulty scenario where the mover
holds the last completion credit while waiting for its holder to retire.
Require the checker to find the circular wait, then demonstrate that the
chosen remedy removes it without introducing starvation.

## FM14 · Kleis safety and refinement proofs

In `theories/fabric_migration_invariants.kleis`, define a legal initial
state and the successor relation. For each action prove initiation and
preservation of the invariants over all admissible inputs. Include failures,
reordered completions and repeated moves. Extract observable guarantees
from the invariant rather than assuming correct final state as a guard.

1. Extents are disjoint, accounted for and unavailable for reuse until safe.
2. Ordinary access resolves through exactly one current binding. While gated,
   only previously admitted work and approved migration operations can act.
3. Prove copy fidelity by induction on the copied prefix for any offset.
   Publication requires all bytes and associated protected cells to agree
   with the drained source. Validate checked arithmetic at the final byte.
4. Preserve identity, rights and guest addresses through migration. Prevent
   old acknowledgements from retiring new pins, including moves away and
   back, duplicate messages and finite counter exhaustion.
5. On failure prove exactly one recovery owner and outcome. No unconfirmed
   write or stale translation may reach an extent after its release.

Start with bounded instances. For a general result supply an induction or
a justified reduction for arbitrary holder counts, object counts and spans.
Otherwise state the exact bound. A model that treats an atomic switch as a
primitive still needs a proof that the actual multi-step update refines it.

## FM15 · Progress and adversarial verification

The [bounded report](migration-progress.md) and [evidence](migration-protocol.json)
record the first pass. Investigate independent retirement for revoked
objects before treating recovery as complete.

The design for `scripts/check-migration-protocol.py` builds on the existing
[control checker](../scripts/check-fabric-migration.py) and the unit-arc
checks in [check_entry_net.py](../scripts/check_entry_net.py). Keep SH03
and SH04 behavior intact. Add tests for multiple initially marked resources,
explicit terminal sets and recurring protocols. Give every transition and
resource a stable component ID. Map each marking to its abstract Kleis state.
Compare enabled actions and successors in both directions, documenting
any internal steps that leave the abstract state unchanged.

- Run complete reachability at declared bounds. Fail on truncation, missing
  actions, unknown solver results or a disappearing negative witness.
  Save state counts, limits, initial markings and shortest failing paths.
- Label internal and environment transitions. Check for dead ends before
  adding observer edges. Draw the wait-for graph for blocked requests.
  Quiescent idle with no outstanding work is a valid outcome.
- Check for fair infinite executions that keep a specific admitted request
  pending. Search strongly connected components with the fairness conditions
  and retain a prefix and repeating cycle for violations. An exit edge
  alone does not force the scheduler to take it.
- State which continuously enabled actions receive weak fairness, how
  arbitration bounds overtaking, and which hardware acknowledgements must
  eventually arrive. Remove each assumption in turn and retain witnesses.
  Model permanent silence separately from finite delay.
- Mutate one rule at a time. Include early pin release, skipped metadata,
  missing invalidation, epoch reuse, premature scrubbing and a recovery
  operation that requires the frozen object's stack.

The [teardown analysis and FM15.01–07 plan](teardown.md) covers independent
retirement authority, generation changes and recovery after revocation.

## Before FM16 · Hardware contract review

Review the [state, action and evidence tables](hardware-contracts.md).
Run `python3 -B scripts/check-hardware-contracts.py` to detect vocabulary
drift. Require explicit decisions on reset scope, command fencing and
result retention before treating the model as an implementation contract.

## FM16 · Implementation evidence

[FM16.01](implementation-evidence.md) records the first serialized replay.
[FM16.02](concurrent-drain.md) separates CPU and DMA pins, physical finals
and invalidation receipts in the standalone fixture.
[FM16.03](copy-recovery.md) exercises copy interruption and faults on
both sides of publication. [FM16.04](controller-restart.md) checks warm
restart with a retained Fabric and result sink. [FM16.05](executor-fence.md)
requires an empty modeled controller pipeline before accepting the fence.
[FM16.06](endpoint-replay.md) retains evidence through suspension
and checks backpressure and replay. Physical fencing and power-loss
recovery remain open. Fixed-placement CPU work can proceed independently.

Keep reference probes separate from the standalone build. Replay the
[original Fabric schedules](placement-investigation.md) and [device cases](device-placement.md)
against the selected contract. Include refused and deferred moves in the
oracle. A serialized implementation may legally defer a request that the
current harness expects to complete immediately.

Compare per-event identities, versions, ranges, grants, data, tags, queue
ownership, fault and acknowledgement order. Repeat on QEMU and RTL when
available. Archive reproducible traces and report model bounds, assumptions
and key counterexamples with the proof results. Promote to Anka only after
reviewing the contract and checking the implementation against it.

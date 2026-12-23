# FM15 extension · Teardown after revocation

**Proposed contract for MCPUR2.** The kernel decides when an object
should be retired. Fabric owns the record of outstanding physical work.
Revoking the right to submit new work cannot cancel a write already in
flight. Recovery needs narrowly scoped authority that survives the loss
of the caller's grant.

## Why a separate path is needed

In the [FM15 witness](migration-progress.md#the-stranded-pin), DMA pins
an open object and the grant is revoked before migration closes admission.
A silent device leaves no ordinary completion. Migration requires a live
grant to close, and the only independent isolation event requires a
migration timeout. Requiring a move to clean up a revoked object leaves
the pin stranded. This is a model finding, not a demonstrated remote
vulnerability in the running system.

The proposed remedy is an independently authorized retirement operation.
It can freeze further submissions and initiate isolation without allocating
a migration destination, publishing a binding or restoring a grant.

## What triggers teardown?

| Event | Policy and required response |
| --- | --- |
| Normal exit or authorized destruction | Resolve ownership and shared references. Close the retiring lifetime and prefer normal drain. |
| Process or driver failure | A trusted supervisor takes responsibility for abandoned operations. A failed driver cannot attest its own isolation. |
| Capability withdrawal | Block the affected access. Revoking one borrower's permission alone does not authorize destroying a shared object. |
| Revoked object with outstanding work | Record pending cleanup atomically with denial of new submissions. The controller must be able to discover it even if the caller disappears. |
| Device timeout or removal | Quarantine affected work and request independent isolation. Neither a timer nor unplugging proves that downstream writes have settled. |
| Migration already active | Serialize with its recovery owner. Preserve the published side and avoid a second scrub or notification. FM15.07 must define this handoff. |

A network disconnect may close a session and eventually release a last
reference. It supplies neither an object selector trusted by Fabric nor
permission to reset a device. A timeout during otherwise authorized use
can trigger diagnosis without granting authority to destroy the object.

## Authority boundary and ordering

1. Under the admission interlock, validate the lifetime and retirement
   decision, close every alias and retain the outstanding-operation records.
   A racing issue must either appear in the retained set or fail.
2. A trusted controller claims that specific retirement once. It can inspect
   custody metadata, request scoped isolation and submit evidence. It has
   no generic user-data read/write, grant minting, migration publication,
   arbitrary physical remapping or unconditional free operation.
3. Drain normally. On deadline keep the extent charged and enter quarantine.
   For each pin, accept only a matching final effect or trusted isolation
   covering blocked submissions, queued and posted operations, downstream
   effects and visibility. A CPU pin needs its own retirement evidence.
4. After all pins and translations are retired, require independent release
   authorization and confirmed scrubbing before reuse. A retained reference,
   missing evidence or uncertain reset history must prevent reclamation.
   Never allocate mandatory recovery resources from the object being frozen.

![FM11 waiting for independent final or isolation evidence](../docs/images/fm11r-wait.png)

This [FM11 screenshot](migration-recovery.md) starts after closure.
It illustrates the evidence requirement. The missing pre-close path
requires its own model.

### Generation changes are a separate obligation

At Anka revision `b1c0b09`, [Fabric::revoke](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L305-L317)
advances the generation and marks an eligible object revoked. The FM14
single-lifetime model instead clears a Boolean grant. Do not silently
treat these semantics as equivalent.

For example, an operation accepted at generation 17 can finish after
revocation advances the object to 18. Its completion may settle the
recorded generation-17 debt only. It must never authorize generation-18
access or discharge another request. Retain a protected record keyed by
object, original generation, placement epoch, physical extent identity,
port/device and ticket. Include pending effects, isolation scope, cleanup
owner and retirement identity. Keep it until trusted retirement, reject
replay and refuse unsafe counter reuse. A missing record is not proof
that the operation finished.

## Threats and containment

| Failure or abuse | Required protection |
| --- | --- |
| Forged teardown or confused driver | Authenticate the principal, check scope and require an independent Fabric decision. Never trust a user-supplied privilege flag. |
| False or replayed completion | Bind evidence to the exact outstanding work and trusted issuer. Consume it once. |
| Device writes after reset | Hold the physical extent until the whole path is fenced. Otherwise a delayed write could corrupt the next owner. |
| Shared device reset | Determine the actual isolation domain. Coordinate every affected user before a wider reset. |
| Repeated disconnects, crashes or destruction requests | Coalesce duplicates. Bound pins and queued teardown per domain. Apply admission backpressure and reserve independent recovery service. |
| Exhausted credits or frozen controller stack | Provide independent stack, queue, scheduling and evidence paths. Retain custody on failure. |

The primary externally induced risk is resource exhaustion through
ordinary workloads. Premature release could also compromise memory
integrity across domains. These are threat scenarios requiring tests.
No external interface should accept a raw teardown command.

Linux provides two useful comparisons. Its [DMA Engine guide](https://docs.kernel.org/driver-api/dmaengine/client.html)
requires synchronization after asynchronous termination before memory
reuse. [VFIO's isolation discussion](https://docs.kernel.org/driver-api/vfio.html)
explains why physical isolation can cover several devices. Anka's
implementation must establish its own hardware guarantees.

## Extended verification plan

| Step | Deliverable and acceptance evidence |
| --- | --- |
| FM15.01 | Define teardown authority and lifecycle. Replay the stranded pin, exercise ordinary drain and delayed isolation, and preserve the wait when evidence is absent. |
| FM15.02 | Track outstanding records through generation changes. Test late, stale, duplicate, cross-port and exhausted identities, including object recreation. |
| FM15.03 | Prove non-amplification. Reject wrong principal, object and scope. Check that no cleanup edge can grant access, publish a move or leak data. |
| FM15.04 | Prove isolation and reclamation ordering. Remove each fence condition, invalidation or scrub confirmation in turn and require a counterexample. |
| FM15.05 | Model adversarial churn, repeated requests, shared ownership and quotas. Check bounded retained work and service for unrelated domains. |
| FM15.06 | Check wait-for cycles, reserved capacity and fairness. Distinguish permanent external silence from internal deadlock. Retain shortest paths and starvation cycles. |
| FM15.07 | Compose with concurrent migration, reset, destruction and reuse. Check both orderings around publication, unique responsibility and one outcome per operation. |

Retain the original FM15 witness as a control. Recheck FM14 safety when
the relation changes. Promotion to FM16 needs an explicit mapping from
these abstractions to the implementation and a list of remaining hardware
assumptions.

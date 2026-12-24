# HI02 · Revocation between admission and first fetch

**A committed stored launch survives a change to the hosted test policy.
Revoking the local executable object in Fabric prevents execution of that
object.** These are distinct events. The stored launch path inspected here
does not propagate a later provider decision into the child's private Fabric.

## Five controlled orderings

The [probe](../scripts/audit-hi02-first-fetch.py) stages the current Anka
working files (`71c7841` with local changes) and instruments the real SR110
file-backed stored launch fixture in that temporary build. It uses the
ordinary scheduler, protected launcher and Anka64Core. The child starts
in a sealed launcher whose first instruction calls the application.
The [receipt](evidence/hi02/first-fetch.json) records input hashes and
child fetches in order. A successful fetch alone does not prove retirement.

| Event | Child observations | Process result |
|---|---|---|
| 1. No change | Launcher, application, return to launcher | Exited 42 |
| 2. Set execute policy invalid after commit, before scheduling | Same fetch sequence as control | Exited 42 |
| 3. Revoke launcher object before scheduling | First launcher fetch reports StaleGeneration | ProtectionFault |
| 4. Revoke application object before scheduling | Launcher fetch succeeds. No application fetch attempted | ProtectionFault |
| 5. Revoke application after CALL reaches its target PC, immediately before fetch | Launcher fetch succeeds. First application fetch reports StaleGeneration | ProtectionFault |

In every case admission revision advanced to one and the original charge
was restored after dropping the report. Post-commit failure still consumes
the admission. The existing SR110 tests separately exercise revocation
during authorization, timeout, replay, unwind and default denial.

## Where the checks happen

Paths are relative to Anka's `src/anka64`.

1. In `dev_runner.rs:759–789` ordinary spawn creates a child during a
   parent-only scheduling round. The runner finds its process key and
   invokes the admission callback before another scheduling round.
2. In `os/compiler_retry/publication/consumer/published/storage/launch.rs:151–194`
   the callback locks policy, validates evidence, samples fresh time and
   checks custody. After `authority::allowed` it updates revision, challenge
   and active state. The lock ends before dispatch. Case 2 acquires that
   same mutex with try_lock and sets the test policy's valid field false.
   This would deny another validation. It leaves the child's grants intact.
3. `os/application_entry.rs:67` builds the CALL and exit sequence.
   `core/calls.rs:33–51,166` checks the startup context, sealed generations,
   mappings and fetch permission on both objects during protected CALL.
   This explains the early stop in case 4.
4. `core.rs:1100–1136` fetches each word through Fabric before decode.
   `fabric.rs:309–316,1076–1110` advances generation on object revocation
   and checks covering capabilities against current state. A successful
   CALL cannot cache permission for the next fetch. Case 5 isolates this
   second check.

## Decision for Anka

The existing Kleis `sr110_launch` in `theories/anka110_stored_retrieval.kleis:130`
checks execution authority at admission and advances the admission state.
`rr110_launch` in `theories/anka110_stored_restart.kleis` delegates to it.
Neither transition models an intervening scheduler step or first fetch.
Case 2 is consistent with admission-time authorization. It would violate
a stronger requirement that every locally acknowledged withdrawal prevent
a still-pending launch.

For native activation, define when an external withdrawal becomes effective
on this machine. The provider may be remote or unreachable. A remote policy
change and a locally acknowledged withdrawal have different ordering.
Specify the permitted delay or lease expiry separately.

Recommended HI03 contract for a locally acknowledged withdrawal:

* Native kernel software maps the affected grant to its pending contexts
  and requests local invalidation. Keep provider protocol and user policy
  in software. Avoid global code-object revocation for a single principal
  when peers share that image.
* CPU and Fabric serialize activation and invalidation for the same boot,
  grant identity and epoch, process generation, domain, launcher and image.
  If withdrawal wins before activation, no launcher instruction may run.
  If it wins after CALL but before application fetch, no application
  instruction may run. Preserve unrelated grants and replay history.
* Define completion for already active cores, including prefetched words,
  pending returns and acknowledgements from other CPUs. Keep retirement
  and cleanup available after loss of user authority. Reuse the existing
  [reset and drain requirements](HI01-reset-domains.md).

Next test two contexts sharing code with distinct grants, including a
replacement grant and a delayed withdrawal of the old identity. Prove
that the unaffected peer runs and that a stale acknowledgement cannot
activate a replacement context. This probe revokes whole objects and
cannot establish per-grant isolation, multicore ordering or cancellation
after fetch. It exercises neither a live Keycloak session nor QEMU or FPGA.

## Reproduce

Run `python3 -B scripts/audit-hi02-first-fetch.py` in anka-cranelift.
The script checks staging hashes, runs seven existing SR110 tests and
one five-case test offline in release mode, and prints the receipt.
The events are deterministic test interleavings. No timing race or
change to the Anka working files is required.

The [shared-executable investigation](HI02-shared-exec.md) tests exact
grant withdrawal across two child domains using one sealed object.

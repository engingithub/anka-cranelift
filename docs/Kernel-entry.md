# SH01 candidate for protected kernel entry

[The guarded Petri net](../theories/kernel_entry.kleis) covers one requested
event on one core. It is a proposal in anka-cranelift. Keep it here until
the [system audit](Rust-system-audit.md) and implementation can justify its
hardware assumptions.

The [SH02 authority audit](Kernel-authority.md) refines the reservation and
readiness guards and tests the current CPU boundary.

## Why another net?

In Anka 3aebc72, `theories/anka_interrupts.kleis` checks coalescing,
masking, delivery and event return. Its handler always has a transition to
return readiness. Running it with Kleis 1.0.0 passed 46 examples and
disproved the two intentional false witnesses. The lifecycle, block device
and userspace driver nets address other parts of the system. I found no
existing net that models loss of authority at supervisor instruction fetch.

In the Rust CPU experiment TRAP left SP and the process domain unchanged.
The first supervisor fetch succeeded with a live RX grant in that domain,
failed with NoCapability when the grant was absent or held only in another
domain, and failed with StaleGeneration after revocation. These failures
left one outstanding event. The host can end the process today. The
standalone guest needs an independent way to make progress.

## Scenarios

| Change at the indicated step | Candidate result |
|---|---|
| Remove process RX, invalidate user SP and exhaust ordinary memory | Reserved kernel resources still permit vector fetch |
| Deny a request while kernel resources are healthy | Return a denial to the caller |
| No free protected event slot | Enter emergency without a fabricated frame |
| Lose trusted executable authority, kernel stack or domain before fetch | Divert before service |
| Lose resources during service or before ERET | Divert with the saved frame quarantined |
| Substitute another caller or run under the wrong supervisor | Reject return |
| Emergency code and stack both available | Request reset |
| Either emergency resource unavailable | Critical stop |

## Reproduce

With Kleis 1.0.0 on PATH run `python3 -B scripts/check-kernel-entry.py`.
The [checker](../scripts/check-kernel-entry.py) requires 19 named proofs
and seven [deliberate counterexamples](../theories/kernel_entry_false_witnesses.kleis).
Solver errors and unknown results fail the run. A separate guarded arc
table explores 13 reachable markings and 15 edges. The checker generates
Kleis comparisons for 32 guard valuations per marking, including sinks
(416 checks), and prints all 12 paths. Five mutations must be detected:
a stuck fetch, recursive emergency, skipped return validation, reliance on
user RX and a substituted destination.

## What the evidence means

KE01–KE04 prove induction, enabledness and a strict decreasing rank.
Every active marking can advance. Every episode reaches an explicit
outcome in at most five firings if enabled steps execute. Healthy episodes
return in four. No active deadlock or firing cycle occurs in this model.
Reset requested and critical stop are terminal failures of service.
Counting them separately prevents a false claim of uninterrupted operation.

Before promotion, refine the readiness predicates against real boot grants,
revocation, stack and frame reservations. Verify the actual saved register
and pointer images, domain identity across reuse, and protected handler
frames. Compose with pending interrupts, nesting, blocking and scheduling.
Check progress when a device stalls and specify a recovery or fail-stop
contract independent of the failed resource. Compare implementation traces
for every edge, including failed fetch and ERET, on the CPU model and the
standalone QEMU machine. The present proofs cover no physical timing,
hardware reliability or ability to reboot after a reset request.


## Graph Editor and explicit token firing

[![Kleis Graph Editor showing the Anka64 entry net and a path to critical stop](images/kernel-entry.png)](images/kernel-entry.png)

*The editor finds 14 markings and 21 edges. The red token marks the live
simulation start. The independent explorer at right follows a failed fetch
to a critical stop with a retained frame. Open the image for full resolution.*

To reproduce the selected state in Kleis `6a94dff1`, enable **Show component
IDs**, select **Simulate → Explore from start** and follow
`enter → fetch_fault → critical_stop`. The [SH03 entry refinement](Trap-entry.md)
expands the first handoff through the supervisor stack write.

Open [the editor net](../theories/graph-editor/kernel_entry.kleis) in the
Kleis Graph Editor with the `petri_net` domain. The server needs to see
`theories/graph-editor/kernel_entry.kleis` under its working directory
and have access to the Kleis `std_template_lib` directory. The file follows
the format in `kleis/examples/petri-nets/graph-editor/linear.kleis`.

The editor graph has 14 places, 19 transitions and 53 directed unit arcs.
Like `mutex_verified.kleis`, a transition needs a token at every input.
Firing removes those tokens and adds one at each output. Unlike the
guarded model, all structural alternatives are available. The guard values
choose which alternative a CPU can take in a particular situation.

- Entry produces tokens in `fetch`, `frame` and `bank`. A successful or
  denied ERET consumes all outstanding resources and the return decision.
- Emergency paths surrender the bank. A failed reservation produces
  `empty`, while a later fault retains `frame`. These tokens distinguish
  failure before saving a context from failure after saving one.
- Six observation transitions join the six terminal markings at a single
  editor sink. They close the recorded trace. No CPU transition reclaims
  a quarantined frame here. Read the preceding outcome to distinguish
  denial, success, reset request and critical stop.

The checker reads the actual editor arcs and explores token distributions
from the source. It rejects duplicate arcs, non-bipartite connections,
multiple tokens in any place, unreachable transitions and differences from
the guarded model's possible successors. It checks all 13 CPU markings
plus the single observation sink. Every reachable marking has a path to
the sink, which holds the only remaining token at completion. This is
workflow completion of the observation, not a guarantee of machine recovery.

A local test with the Kleis server loaded the graph and stepped through
`enter → fetch_ok → permit → eret_ok → observe_ok`. The editor reported
completion. The CLI checker covers alternate branches independently of
the editor's round-robin choice.

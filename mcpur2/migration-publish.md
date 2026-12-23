# FM12 · Copy, publish and recover

**Publication changes which extent the scrubber may erase.** Until the
switch, A is authoritative and B is private. A copy timeout keeps both
extents charged. Even if the engine later reports success, the mover must
finish the abort it already selected. After the switch, B is authoritative.
A fault can delay cleanup but cannot make A authoritative again.

[![Kleis Graph Editor showing the rollback path above publication and the independent CPU and DMA invalidations below it](../docs/images/fm12.png)](../docs/images/fm12.png)

The [Petri net](../theories/graph-editor/migration_publish.kleis) starts
at [FM11 ready](migration-admission.md). Admission stays closed. This
attempt holds both extents, the drained source image and a reserved
cleanup path as required by the [credit experiment](migration-recovery.md).
The scrubber token represents guaranteed capacity for this attempt.
Sharing that capacity across attempts remains an FM13 question.

## Before the switch

| S2 · Copy timed out | S5 · Final publication decision |
| --- | --- |
| [![Quarantine retains the engine and both extents until a late fence](../docs/images/fm12-timeout.png)](../docs/images/fm12-timeout.png) | [![Publication competes with stale authorization and version exhaustion](../docs/images/fm12-decision.png)](../docs/images/fm12-decision.png) |
| `begin → copy_timeout` | `begin → finish_fenced → verify_image` |

* **S2.** The engine may still write B. Only a trusted final fence moves
  the attempt to discard. If that event never arrives, B stays private
  and unavailable. The timeout itself grants no permission to scrub.
* **S5.** Image verification includes initialization and protected tags.
  The decision must still recheck live rights, identity, generation,
  placement, reservation and version availability in the same operation
  that changes the binding. A stale grant or exhausted epoch leads to
  discard. A metadata mismatch reaches discard directly from S3.
* **S4.** All rollback paths have final evidence. Scrub B and retain A.
  The model treats scrubbing and releasing the discarded extent as a
  single successful completion. A real allocator must wait for completion.

## After the switch

| S13 · Fault with DMA outstanding | S15 · Both recipients acknowledged |
| --- | --- |
| [![Only the DMA acknowledgement can advance the contained attempt](../docs/images/fm12-delay.png)](../docs/images/fm12-delay.png) | [![Forward recovery can scrub A after both invalidations](../docs/images/fm12-recover.png)](../docs/images/fm12-recover.png) |

From S5 choose `publish → ack_cpu → post_fault`. S13 retains the old
extent, the new owner and the scrubber. Withhold `ack_dma` and cleanup
cannot proceed. Supply it and S15 permits `recover_scrub` only under the
assumption that trusted recovery has reconstructed B's ownership. The
editor displays a shortest path, so S15 may show the fault after both
acknowledgements. Both orderings reach the same marking.

MCPUR-2 will need evidence of which side of publication a fault occurred
on. If custody is uncertain, keep both extents quarantined. This model
assumes an atomic ownership change and has no torn-publication state.

## Reproduce the bounded result

Run from the repository root with Python, Kleis and the Z3 CLI available.

```sh
python3 -B scripts/check-migration-publish.py
```

For the screenshots, copy the linked net into the Kleis serving directory
under `examples/petri-nets/graph-editor/`. Load `migration_publish` in
the Petri editor, turn on **Show component IDs**, choose **Fit**, then
**Simulate → Explore from start**. Use S0 to restart either trace.

The editor completed **17 markings, 26 edges, one observation sink,
zero deadlocks and no cycles**. All markings and labeled edges in the
captured response matched the [independent checker](../scripts/check-migration-publish.py).
Inspect the outcomes before the observers merge them.

| Complete histories with all events available | Count | Scrub target |
| --- | ---: | --- |
| Timeout with late fence, bad metadata, stale grant or exhausted version | 4 | B |
| Publication with either acknowledgement order | 2 | A |
| Publication with a fault before, between or after acknowledgements | 6 | A after recovery |

The checker separately withholds the late fence, each acknowledgement
and recovery service. Each omission exposes a wait. Missing either
acknowledgement prevents every post-publication release. The editor's
zero deadlocks therefore depends on external events remaining available.

Five missing-arc mutations were detected. The [Kleis guards](../theories/migration_publish.kleis)
passed seven obligations and 320 probes covering 256 decision inputs,
four version boundaries, 24 scrub cases and 36 byte and tag cases.
The copy projection splits one eight-byte protected cell into two chunks.
Arbitrary lengths, tag provenance, actual hardware fencing, reset during
scrubbing and composition with competing movers remain open.

## Kleis issue at the last legal increment

**Resolved after FM13.** [Kleis PR 95](https://github.com/engingithub/kleis/pull/95)
merged as `1ed31481`. The installed release produced the expected three
verdicts during FM14.01. The observations below describe the earlier binary.

A standalone ground assertion for epoch `18446744073709551614` failed
during the first run. The equivalent conjunction passed. This reproduces
without Anka imports on the local Kleis 1.0.0 binary (checkout `6a94dff1`).
Save this as `boundary.kleis` and run `kleis test boundary.kleis`.

```kleis
define choose(e : ℤ) = if e < 18446744073709551615 then 4 else 6
example "direct" { assert(choose(18446744073709551614) = 4) }
example "compound" { assert(choose(18446744073709551614) = 4 ∧ true) }
example "opposite" { assert(choose(18446744073709551614) = 6) }
```

| Assertion | Expected | Observed |
| --- | --- | --- |
| direct | pass | fail |
| compound | pass | pass |
| opposite | fail | pass |

The original FM10 MS10 assertion combines two cases in a conjunction.
Its success alone cannot rule out this discrepancy. FM12 keeps the epoch
symbolic and checks the integer threshold separately through Z3's SMT-LIB
interface at zero, maximum minus one, maximum and maximum plus one. Both
checks allow the last increment and refuse wrap. The direct Kleis form failed on the original binary.

### Evaluator diagnosis from FM13

The defect reproduces in Kleis without Anka code. At Kleis revision
`6a94dff1`, the relevant paths are relative to the Kleis checkout.

1. `src/evaluator/builtins.rs:157` dispatches integer less-than to
   `builtin_comparison` in `src/evaluator/helpers.rs:184–205`. Its
   operands are `f64`. The call to `eval_numeric` in
   `src/evaluator/mod.rs:159–161` parses each constant as a double.
   Both 18446744073709551614 and 18446744073709551615 round to
   18446744073709551616. The comparison becomes false and selects 6.
2. `src/evaluator/verification.rs:304–355,629–695` handles a direct
   equality by concretely evaluating each side. The incorrect 6 matches
   the opposite assertion immediately. On mismatch the solver receives
   the reduced equality, losing the original comparison. The compound
   form can send the original condition to Z3 instead.
3. Run `KLEIS_Z3_DEBUG=1 kleis test boundary.kleis`. The direct case
   routes through equality and returns SAT for the negated assertion.
   The compound case returns UNSAT. The opposite equality passes without
   a solver check. This also explains the misleading Z3 failure label.

Kleis should preserve exact integer operands in comparisons, avoid
floating-point tolerances for exact integer equality, and retain the
original condition for fallback. Test all three forms above. The FM13
investigation did not modify Kleis or Anka.

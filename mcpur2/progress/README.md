# AT08 bounded contention replay

Use sibling checkouts of Anka with PAT1, anka-cranelift and anka-qemu. Build the standalone emulator with `bash qemu/standalone.sh` from anka-qemu. From mcpur2 run `python3 progress/check.py target/at08-run-1` with a fresh output directory. Use `--anka` and `--qemu` to override the reference checkout and emulator executable. The runner stages ignored unit tests in temporary copies. It never changes Anka sources or shares the regression target.

## Protocol

Each generation starts with two CPU adds (A adds 1 and B adds 2) queued on the same word and one prepared device write of 77 on disjoint storage. The fixture closes this batch to further admissions. X is independent backlogged traffic on separate storage. A CPU request retains its identity until dispatch. The synchronous PAT instruction itself has no outstanding pin between steps. The reported pins count queued CPU leases plus the device lease.

The Rust machines share the test scheduler in driver.rs and use their own instruction, interrupt and memory paths. The standalone TCG board implements a separate C scheduler. check.py checks every row against independently specified sequences and runs ten deliberately corrupted traces. Equality between the two Rust schedulers alone would provide no independent evidence of fairness.

Four modes repeat 16 times each. The grant epoch and request IDs increase across reuse.

* **Baseline** gives X eight consecutive wins, then drains A and B. The prefix can repeat for an unbounded external queue because each X completion leaves the same eligible mask and CPU tickets. This is the AT07 starvation witness.
* **Rotation** starts at X, scans X, A, B cyclically, and advances past each winner. A continuously eligible client can be passed by each of the other two at most once before the cursor reaches it. This argument assumes a finite service interval per winner, a fixed ring and no cursor reset on arrival.
* **Timer** excludes A for four opportunities. B commits first. MCPUR uses event entry and return, MCPUR2 executes the required vector store and ERET and QEMU parks its protected bank and applies the K4 ERET helper. Restored A observes B's value.
* **Revocation** removes the grant after A publishes. B must fault and leave the word unchanged.

Each run requests cancellation, stalls the device for five opportunities and attempts retirement while X continues making progress. A terminal completion may win, or confirmed cancellation may suppress publication. The Rust fixtures use revocation and a failed final transaction as the cancellation fence. MCPUR2 also checks that release refuses a live DMA pin. Standalone uses a one-entry test device, not a production DMA controller. The test retries stale receipts, requires scrub before reuse and compares the observed data and word after each transition.

Trace columns are generation, mode, tick, event, request ID, eligible mask, winner, pending mask, pins, grant valid, A and B bypass counts, word, X count, device value, prior word and grant epoch. Bits 1, 2, 4 and 8 stand for A, B, X and the device. The generation is the fixture's logical reuse count. The full trace has 1,024 events, 128 CPU receipts and 64 terminal device outcomes.

## Limit

This is a deterministic test of a proposed queue policy. There is no deployed scheduler shared by the three engines. Native grant and memory checks run inside the fixture. Close and the cancellation requests are harness events. The replay cannot establish real concurrent visibility, lock freedom, indefinite device liveness, or AT09 readiness.

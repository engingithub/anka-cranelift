# FM16.06 · Endpoint evidence during a worker stop

**Stopping the worker must not lose a completed physical operation.**
The [retained inbox](src/restart/inbox.rs) accepts CPU and DMA finals,
copy progress, copy fences and invalidation receipts while the executor
is suspended or fenced. It lives outside the [command pipeline](executor-fence.md).
Draining commands leaves endpoint evidence intact.

| Shared return slot blocked | Independent return slot available |
| --- | --- |
| ![FM11 blocked retirement](../docs/images/fm11r-blocked.png) | ![FM11 protected return path](../docs/images/fm11r-safe.png) |

These [FM11 Graph Editor screenshots](migration-recovery.md) illustrate
why endpoint returns need independent capacity. The Rust replay below
tests a two-entry inbox across worker stops.

## Acceptance and replay

The endpoint uses `Machine::arrive`. A running machine with no backlog
applies the event immediately. A stopped machine validates the event
against the protected work identity and earlier queued evidence. It can
retain two entries. The two-entry limit is a test choice that admits
both port finals and also exercises saturation.

| Response | Responsibility |
| --- | --- |
| Applied | The effect has settled. The sender can retire the event. |
| Buffered | The machine owns the event. The underlying pin or copy remains outstanding until replay. |
| Busy | The sender retains the event and retries before sending later events on the same stream. |
| Stale, Phase or Range | The event was rejected without changing the queue or Fabric. |

After resume, `replay_next` applies the oldest event and removes it
in one exclusive step. Pending entries block new work and direct endpoint
calls. Another stop and independent destruction remain possible. A failed
replay leaves the head in place for containment. The endpoint must preserve
its own ordering. A trusted producer cannot skip refused progress and
claim that a later fence covers bytes the machine never received.

For example, progress through bytes 7 and 16 fills the queue. The final
copy fence receives Busy. After one replay the direct fence still receives
Busy. Only after both progress reports apply can a retry reach Verified.
The executor fence alone cannot authorize publication.

## Evidence

The [Rust replay](examples/inbox.rs) compares each replayed physical
state with a second instance processing events without a stop. It
checks retained progress, both overlapping write orders, copy completion,
late completion after timeout and both invalidation orders in normal and
forward recovery. It varies the executor fence position and a second
stop before, between or after the two replays, with and without final
destruction.

The [archive](evidence/inbox.txt) records 144 schedules and 288 matching
event effects. Each schedule reaches one consumed result. Additional
tests reject foreign machines, wrong ports, stale tickets and attempts,
duplicate receipts, decreasing progress and progress after a fence.
The saturation case checks ordered retry separately.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --offline --locked --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --offline --locked --example inbox
python3 -B mcpur2/check-replay.py
```

## Limits

This is a deterministic single-object fixture. Endpoint identity,
retained storage and eventual retry are trusted. The same Fabric code
executes in both instances, so this comparison targets scheduling and
retention errors. It does not independently verify the entire Fabric
or establish physical bus backpressure, fairness, or power-loss recovery.
These remain separate from the fixed-placement CPU smoke test.

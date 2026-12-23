# FM16.05 · Fencing an interrupted command pipeline

**A stop request alone cannot authorize restart.** The [FM16.04
supervisor](controller-restart.md) now checks a concrete three-slot
[executor](src/restart/executor.rs) before accepting a fence. All three
slots must be empty. While suspended, the worker cannot advance them.
The supervisor can drain them without waiting for that worker to run.

```mermaid
flowchart LR
    Q[Queued] -->|dispatch| E[Executing]
    E -->|commit| R[Response pending]
    R -->|retire| D[Command complete]
    Q -->|stop and drain| C[Cancelled]
    E -->|stop and drain| C
    R -->|stop and drain| K[Keep committed effect and report status]
```

The diagram shows the Rust command pipeline. The FM15.07 screenshots
in the restart report describe object ownership across publication.

## What survives a stop

Each command token includes the worker identity, incarnation and a
checked sequence number. The executor admits one queued request, one
dispatched request and one unretired response. A full response slot
blocks commit before any effect. Commit rechecks the retained attempt
and applies the same transition as the synchronous controller path.
The synchronous path and outcome delivery cannot overtake queued work.

* Before commit, a stopped request can be cancelled without undoing
  anything. The accepted migration stays pending for the next worker.
* At commit, the Fabric effect and command status are recorded in one
  exclusive call. Draining a committed response returns its actual status,
  including denial. It never repeats or reverses the effect.
* After suspension, drain oldest first. A matching stop can be fenced
  only after draining. Restart still requires the same principal and a
  fresh incarnation. An old stop cannot drain a later worker's commands.

For example, a move can be ready to publish as the supervisor latches
destruction. If destruction wins before commit, publication returns
Denied and the attempt enters discard. If publication committed before
the stop, the new side stays authoritative even if the worker never
read its response. A command status is independent of the migration
result held for the protected consumer.

## Replay evidence

The [executor replay](examples/executor.rs) tests Begin, Interrupt,
Publish, Reclaim and Recover. It requests all eight occupancy masks for
each command, with and without destruction during suspension. The oldest
entry carries the command under test. Younger speculative repeats cannot
commit while suspended. An independent instance running the synchronous
path supplies the expected Fabric state for committed commands.

| Observation | Result |
| --- | ---: |
| Schedules requested and checked | 80 |
| Attempts to fence before the last slot drained, all refused | 116 |
| Rust tests across the standalone crate | 28 passed |
| Mutation checks, including nine new executor faults | 39 detected |

Four full-pipeline requests legitimately reach only two occupied slots.
Committing Reclaim or Recover creates a pending result before a third
entry can enqueue. The executor refuses that entry. Each schedule resumes
and reaches one consumer effect. The [archive](evidence/executor.txt)
counts attempted masks, including these refusals.

Additional tests exercise stale tokens, a stalled response, exhaustion,
revocation between dispatch and commit, an old stop against a new
incarnation, a posted DMA write and a timed-out copy. The latter two
retain their own debt after the executor fence. Only the original
endpoint final or engine fence can settle it.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --example executor
python3 -B mcpur2/check-replay.py
```

## Scope

This bounded machine models a single worker and five controller commands.
Close, endpoint signalling, delivery and acknowledgement remain individual
atomic calls. The test assumes the supervisor can stop command admission
and that a dispatched command has no effect before commit. A physical
implementation must account for every downstream request already issued.
The supervisor remains trusted. CPU pipeline quiescence, independent
interconnect buffers and physical reset wiring remain unverified.

The next proposed experiment is to retain endpoint evidence that arrives
while the worker is suspended. Exercise backpressure, replay after restart
and stale evidence across attempts without allowing an executor fence to
settle device debt.

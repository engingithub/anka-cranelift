# FM16.02 · Independent CPU and DMA retirement

**A write reply leaves the physical pin outstanding.** The standalone
[Fabric](src/lib.rs) now admits one CPU transaction and one DMA transaction
simultaneously. Each port has its own checked ticket counter. Equal numeric
tickets on different ports cannot discharge one another.

| Both ports admitted | Waiting for DMA |
| --- | --- |
| ![FM11 admission before closure](../docs/images/fm11-pins.png) | ![FM11 outstanding DMA](../docs/images/fm11-wait.png) |

These [FM11 model screenshots](migration-admission.md) illustrate the
ordering. The [Rust replay](examples/drain.rs) and its [archived results](evidence/drain.txt)
provide the implementation evidence for the subset below.

## Contract exercised

1. Issue captures port, ticket, span, access, generation, placement epoch
   and physical side. Close serializes with admission under exclusive
   machine access. Both slots form the holder census. A later issue
   fails busy, including on the idle port.
2. Prepare fixes the address. A write reply copies the payload into the
   protected slot. Only the matching endpoint fence makes those bytes
   visible, clears overlapping tags and retires the pin. Duplicate replies,
   duplicate finals and attempts to finish a posted request synchronously
   fail without applying another effect.
3. Publication waits for both slots. A posted effect can settle after
   revocation. A revoked attempt then aborts before copying. Successful
   publication copies the drained image and switches binding and epoch
   together. Both images remain present with admission closed.
4. CPU and DMA each invalidate once for this attempt. Reclaim clears
   the obsolete image only after both receipts, then opens the gate.
   Revocation after publication still prevents access. An earlier
   attempt's receipt cannot count toward the next move.

The [FM16.01 replay](implementation-evidence.md) retains synchronous
completion and defers a busy move before acceptance. Its 46 archived
traces still match byte for byte. The explicit close path accepts a move
while busy and denies new admissions during drain.

## Experimental bounds and results

One 32-byte object has a CPU store at offsets 7–8 and a DMA store at
8–9. Both touch byte 8. In the archived witness both reply before closure.
CPU fences first and DMA last. The copy contains `c1 d1 d2`. Reversing
the finals produces `c1 c2 d2`. The oracle updates bytes and tags at
each fence and checks both physical images through reclamation.

The enumerator tries one issue per port. Each admitted store proceeds
through prepare, reply and fence. A rejected issue ends that port's work.
It inserts closure at every prefix and tests both acknowledgement orders
after both ports finish or are rejected. Delayed issue probes also check
that the published gate stays closed.

| Check | Result |
| --- | ---: |
| Pairs of port stages at closure | 25 |
| Complete schedules including acknowledgement order | 940 |
| Early publication probes rejected with state unchanged | 772 |
| Rust tests including both replay matrices | 13 passed |
| Deliberate implementation faults detected across both slices | 12 of 12 |

The silent-DMA control repeats blocked publication and release attempts
after destruction, then supplies a late fence. It checks retained custody
over that finite prefix. No bound on device response time follows.

Run from the repository root.

```sh
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
cargo run --manifest-path mcpur2/Cargo.toml --locked --offline --example drain
python3 -B mcpur2/check-replay.py
```

These are deterministic event interleavings on one worker. Port identity
and acknowledgements come from the trusted harness. The device examples
still use synchronous final effects. The new replay drives posted writes
directly. There is no hardware cache, asynchronous copy engine, controller
reset, device isolation certificate or guest execution in this slice.
The next proposed experiment is to interrupt a private copy and test
rollback before publication and forward recovery after it.

# Phase K handoff

Phase K is open. Keep Phase L on hold.

The last pushed commit is `6a96608` on main. It handles the empty
nested location result. The subsequent indexed sequence and string
changes are local. Check `git status --short` before continuing.
Include the new `compiler/rs031/rows.rs` fixture and this handoff when
saving that work.

## Current results

- Both frozen replays lowered 78,694 of 85,849 items. Two failures
  cleared and none regressed. Both reduced zerovec runs passed 117/117.
- The full regression run passed 311 linked tests, QEMU, MCPUR2 and
  3,290 checksums. Hashbrown 0.15.5, 0.16.0 and 0.16.1 remain built.
- Guest attempt `ZXq3HO` retained 73 archives and failed in 116 units
  across 112 crates. No guest compiler was produced.

## Where to resume

1. In addr2line 0.25.1, `Lines::find_location` now lowers. Trace
   `self.sequences.get(seq_idx)` in `Lines::find_location_range`.
   The frozen replay stops at the first read through the optional
   element after its presence test. Check the returned borrow and
   row count together. `LineLocationRangeIter::next` also fails.
2. In zerovec 0.11.5, use the full guest configuration to reproduce
   `NonNull::<[u8]>::as_ref`. The reduced replay omits this item.
   Check how the data pointer and slice count are carried into the
   shared reference. Keep the bounds and lifetime checks intact.
3. Rerun the [checkpoint procedure](Phase-K.md#recording-a-checkpoint).
   Verify the fresh archives with
   `python3 scripts/check-hashbrown-archives.py target/rustc-anka64/attempt.NAME`.

See [implementation notes](RS03.1.md#indexed-sequences-and-nested-strings)
and [measurements](Phase-K.md#indexed-sequences-and-nested-strings).

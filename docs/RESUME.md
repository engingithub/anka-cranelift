# Phase K handoff

Phase K is open. Keep Phase L on hold.

The pushed checkpoint is `5e7c815` on main. The subsequent optional
sequence and shared byte slice changes are local. Check
`git status --short` and include the new
`compiler/rs031/borrowed_bytes.rs` fixture when saving them.

## Next round

Start with a read-only review of recent changes in `~/git/cee/anka`,
including time and clock services, directory changes (`chdir`) and
related tests. Compare their runtime and compiler contracts with
Anka64 Rust before deciding what to reuse. The push review used
`7d3028e`. The time work appeared in `9b16d52`. Check the current tip.

## Current results

- Both frozen replays lowered 78,695 of 85,849 items. The only gain
  was addr2line's `Lines::find_location_range`. There were no regressions.
- Both guest-profile replays also lowered `NonNull::<[u8]>::as_ref`.
  With Cargo's flags, addr2line lowered 130/131 and zerovec 130/132.
- 313 linked tests, QEMU, MCPUR2 and 3,295 checksums passed.
  Guest attempt `5KyN4g` retained 73 archives but failed in 116 units
  across 112 crates. No guest compiler was produced.

## Remaining Phase K work

1. Trace `LineLocationRangeIter::next` in addr2line 0.25.1. The first
   failing read is the sequence start at offset 16 after a nullable
   lookup. The current check covers the row pointer and count only.
   Verify the numeric field against the active element layout.
2. Reproduce `RawVarZeroCow::drop` and `Clone::clone` using zerovec
   0.11.5 with `alloc`, `derive` and `yoke`. Follow the data pointer
   and count into the slice calls. Keep the owned and borrowed cases
   separate. A borrowed buffer may already be dead at drop time.
3. Follow the [checkpoint procedure](Phase-K.md#recording-a-checkpoint)
   and verify fresh archives with
   `python3 scripts/check-hashbrown-archives.py target/rustc-anka64/attempt.NAME`.

See [implementation notes](RS03.1.md#optional-sequences-and-shared-byte-slices)
and [measurements](Phase-K.md#optional-sequences-and-shared-byte-slices).

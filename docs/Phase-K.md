# Phase K progress

Phase K is open. Phase L remains on hold. This report tracks the pinned
Anka64 backend and guest cross-build. The [implementation notes](RS03.1.md)
describe individual changes and the [Rust roadmap](Rust-native-roadmap.md)
describes later guest execution and self-hosting milestones.

## Completion criteria

- [ ] Lower all items needed by the pinned guest dependency graph. Record
  each excluded profile or item with evidence that the build does not
  require it. Keep failures visible in the unfiltered totals.
- [ ] Build the target standard library and its dependencies with the
  pinned sources and verify the resulting archives with linked consumers.
- [ ] Complete a fresh `bash scripts/build-rustc-anka64.sh --guest` run
  with zero failed crates. Verify the resulting Anka64 artifacts.
- [ ] On the same revision, match both independent replays, pass the
  foundation and std baseline, linked tests, QEMU, MCPUR2 and checksum
  verification. Exercise newly accepted paths and rejection controls for
  invalid types, stale aliases, bounds and tag loss where applicable.

Review the evidence before advancing. Guest compilation of new source
without host assistance and rebuilding the compiler inside the guest
are separate RS07 and RS08 milestones.

## Measurements

| Source checkpoint | Lowered | Failed | Clean profiles / 121 | std lowered / 4,464 | Guest failures / crates |
| --- | ---: | ---: | ---: | ---: | ---: |
| `3f71bb9` overlapping moves | 76,004 | 9,844 | 28 | 3,822 | 103 / 97 |
| `03139c0` insertion and removal | 76,029 | 9,819 | 28 | 3,828 | 103 / 97 |
| `fdd7122` B-tree ascent | 76,094 | 9,754 | 28 | 3,837 | 103 / 97 |
| `38627c3` node initialization | 76,146 | 9,702 | 28 | 3,841 | 103 / 97 |
| `3db5a26` direct replacement | 76,228 | 9,620 | 28 | 3,850 | 103 / 97 |
| `3d3229e` thin pointers | 76,398 | 9,450 | 28 | 3,859 | 103 / 97 |
| `bfabbb4` call-path loads | 76,677 | 9,171 | 28 | 3,871 | 103 / 97 |
| `b3c341d` protected pointers | 77,477 | 8,371 | 28 | 3,896 | 103 / 97 |
| `7d50df7` scalar references | 77,849 | 7,999 | 28 | 3,915 | 103 / 97 |
| `b71385b` record arguments | 78,428 | 7,420 | 28 | 3,932 | 103 / 97 |
| `bfab522` archive and location | 78,431 | 7,417 | 28 | 3,932 | 103 / 97 |
| `b3425e1` pivot and XCOFF | 78,485 | 7,363 | 28 | 3,936 | 103 / 97 |
| `a53ebb0` path component names | 78,486 | 7,362 | 28 | 3,937 | 103 / 97 |
| `4ef5fc2` shared slice queries | 78,488 | 7,360 | 28 | 3,938 | 103 / 97 |
| `3335c83` protected enum distances | 78,498 | 7,350 | 28 | 3,939 | 103 / 97 |
| `04cc91a` shared slices after a scalar | 78,500 | 7,348 | 28 | 3,941 | 103 / 97 |
| `59ed844` shared enum tags | 78,501 | 7,347 | 28 | 3,942 | 103 / 97 |
| `59fc3c5` component views | 78,514 | 7,334 | 28 | 3,945 | 103 / 97 |
| `5f5af57` component parsing | 78,515 | 7,333 | 28 | 3,946 | 103 / 97 |
| `2a439d6` remaining path | 78,516 | 7,332 | 28 | 3,947 | 103 / 97 |
| `3f4c683` root comparison | 78,517 | 7,331 | 28 | 3,948 | 103 / 97 |
| `cdaab70` filename split | 78,520 | 7,328 | 28 | 3,949 | 103 / 97 |
| `169e27e` reverse filename split | 78,524 | 7,324 | 28 | 3,953 | 103 / 97 |
| `ebee4a6` prefix formatting | 78,525 | 7,323 | 28 | 3,954 | 103 / 97 |
| `b0c59db` prefix equality | 78,526 | 7,322 | 28 | 3,955 | 103 / 97 |
| `f914d65` host macros | 78,527 | 7,322 | 28 | 3,955 | 120 / 114 |
| `eb583f7` predicate searchers | 78,533 | 7,316 | 28 | 3,955 | 120 / 114 |
| `3cda680` thread-local access | 78,597 | 7,252 | 28 | 3,963 | 120 / 114 |
| `6764aba` optional string arguments | 78,626 | 7,223 | 28 | 3,964 | 120 / 114 |
| `2b10779` rehash callbacks and scoped-tls | 78,656 | 7,193 | 29 | 3,964 | 119 / 113 |
| `3e668f5` control-byte slices | 78,659 | 7,190 | 29 | 3,964 | 119 / 113 |
| `a373ce2` hash iterator group reads | 78,662 | 7,187 | 30 | 3,964 | 118 / 113 |
| Control pointers and scans after `a373ce2` | 78,692 | 7,157 | 32 | 3,964 | 116 / 112 |
| Empty location results after `076a3f6` | 78,692 | 7,157 | 32 | 3,964 | 116 / 112 |
| Indexed sequences and nested strings after `6a96608` | 78,694 | 7,155 | 32 | 3,964 | 116 / 112 |
| Optional sequences and shared byte slices after `5e7c815` | 78,695 | 7,154 | 32 | 3,964 | 116 / 112 |

### Optional sequences and shared byte slices

Two independent builds agreed on all 85,849 frozen keys, statuses and
first diagnostics. Only `Lines::find_location_range` changed, from
failed to lowered. All 341 original record callers still lower.
With the guest Cargo arguments, both builds agreed on 130/131 for
addr2line and 130/132 for zerovec. The latter includes the recovered
`NonNull::<[u8]>::as_ref` absent from the frozen replay.

Survey `run.1e81g8as` matched the prior 15,173 results by profile,
item, status and diagnostic after normalizing mangled symbols. Eight
survey tests and 313 linked tests passed. QEMU and MCPUR2 each passed
seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,295 checksums passed.

Guest attempt `5KyN4g` exited 101. The failed units, crate counts and
73 archive names match `ZXq3HO`. Cargo reported 66 crate names and six
cache hits. Of the 73 archives, 42 contained 9,005 objects and 31
held metadata alone. The linked hashbrown probe passed for 0.15.5,
0.16.0 and 0.16.1. After normalizing attempt paths, only
the two targeted first errors changed. The new blockers are
`opaque NonNull byte access` in addr2line's `LineLocationRangeIter::next`
and `unprotected or mismatched slice argument` in zerovec's
`RawVarZeroCow::drop`. The full zerovec replay also reports the latter
in `RawVarZeroCow::clone`. Neither target crate produced an archive.
No guest compiler was produced. Phase L stays on hold.

### Indexed sequences and nested strings

Two independent backend builds agreed on all 85,849 frozen item keys,
statuses and first diagnostics. Two failures cleared, with no regressions
or other diagnostic changes. They were addr2line's `Lines::find_location`
and measureme's `StringComponent::serialize`. All 341 original record
callers still lower. The 121 profiles exclude zerovec. Both backends
separately lowered all 117 items in the reduced zerovec 0.11.5 profile.

Survey `run.57fg7x30` passed the foundation and std gate. Eight survey
tests and 311 linked tests passed, including the two new
[layout tests](RS03.1.md#indexed-sequences-and-nested-strings).
QEMU and MCPUR2 each passed seven borrow faults, 24 returns, 12 heap
runs and six heap fault controls. All 3,290 checksums passed.

Guest attempt `ZXq3HO` exited 101. The failed units and 73 archive
names match `fh87Qh`. Cargo reported 66 crate names and six cache hits.
42 archives contained 9,005 objects and 31 held metadata alone.
The linked hashbrown probe passed with 76, 84 and 102 objects for
0.15.5, 0.16.0 and 0.16.1 respectively. After normalizing attempt paths, only two first diagnostics changed.

| Crate | Previous item | New item |
| --- | --- | --- |
| addr2line 0.25.1 | `Lines::find_location` | `Lines::find_location_range` |
| zerovec 0.11.5 | `ZeroSlice<u8>::try_from_bytes` | `NonNull::<[u8]>::as_ref` |

Both new failures report `opaque NonNull byte access`. Neither crate
produced a target archive. No guest compiler was produced. Phase K
stays open and Phase L remains on hold.

### Empty location results

Both frozen replays agreed on every key, status and diagnostic for
85,849 items. Only `addr2line::line::Lines::find_location` changed
its first diagnostic, from `unprotected record field` to
`opaque NonNull byte access`. Both replays still lower all 341 original
record callers. The seven focused profiles retained 6,303 successes
and 938 failures.

Surveys `run.6zbum804`, `run.k_2hg66h` and `run.q79cwfxh` matched
the previous 15,173 results by profile, item, status and diagnostic
with mangled symbols normalized. Fresh std builds vary in unit names
and item order. Eight survey tests passed. Both complete runs passed
309 linked tests, including the empty location case. The compiler
rejected the populated location control. QEMU and MCPUR2 each passed
seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,287 checksums passed.

Guest attempt `fh87Qh` exited 101 with the same failed crates and
unit counts as `GADbon`. After removing attempt paths, only the
addr2line diagnostic changed. Cargo retained all 73 archives across
66 names, including six cache hits. Of these, 42 contained 9,005
Anka objects and 31 contained only metadata. The linked hashbrown probe passed with
76, 84 and 102 objects for 0.15.5, 0.16.0 and 0.16.1 respectively.
No guest compiler was produced. The std blocker remains the trait object in `forget`.

Next, trace the first read of `sequence.rows` after indexing the
sequence slice. See the [layout and replay notes](RS03.1.md#empty-nested-location-results).
Phase K remains open and Phase L stays on hold.

### Hashbrown control pointers and scans

Both independent backends agreed on each of the 85,849 outcomes and
diagnostics. The 30 recoveries span 13 profiles, including 15 instances of
`RawTableInner::ctrl`, 13 instances of `full_buckets_indices` and two
iterator defaults. The seven focused replays agreed on 6,303 lowered
and 938 failed items. All 341 original record callers still lower.

| Hashbrown | Failed before | Failed now | Guest AOM members |
| --- | ---: | ---: | ---: |
| 0.15.5 | 0 | 0 | 76 |
| 0.16.0 | 1 | 0 | 84 |
| 0.16.1 | 4 | 0 | 102 |

Guest attempt `GADbon` retained all 71 archives from `3YWB4a` and
added the 0.16.0 and 0.16.1 libraries. Cargo reported 73 target
archives across 66 names, with six cache hits. Of these, 42 contained
9,005 Anka objects and 31 held metadata alone. All three hashbrown
archives were fresh. The only changes in failed units and first
backend diagnostics were the two hashbrown successes. The build
exited 101 with 116 failed units across 112 crates. No guest compiler
was produced.

The [archive probe](RS03.1.md#hashbrown-control-pointers-and-scans)
links the 0.15.5 iterator, both 0.16 cursors, the 0.16.1 scan and both
default iterators. It uses the matching guest core and alloc archives.
The missing alloc provider caused the earlier `InvalidProtectedLayout`.
Linker checks are unchanged.

Surveys `run.kf64ohi0`, `run.lzqda680` and `run.4wyabdrw` matched
the 15,173-item baseline. Eight survey tests passed. Both full runs
passed 308 linked tests, 118 rejection controls and 41 additional
negative cases. QEMU and MCPUR2 each passed seven borrow faults,
24 returns, 12 heap runs and six heap fault controls. The host AOM
comparison and all 3,286 final checksums passed.

Next, trace the unprotected record field in
`addr2line::line::Lines::find_location` and compare the failing
projection with the corresponding layout in zerovec. The std blocker
remains the protected trait object in `forget`. Phase L stays on hold.

### Hash iterator group reads

Two independently built backends agreed on all 85,849 items. Only
the three hashbrown iterator failures changed. All 341 original record
callers still lower. Std, thorin-dwp, tracing-subscriber, type-map
and scoped-tls retained their previous results.

| Focused hashbrown version | Items | Failed before | Failed after | Newly lowered |
| --- | ---: | ---: | ---: | --- |
| 0.15.5 | 76 | 1 | 0 | `RawIterHashInner::next` |
| 0.16.0 | 84 | 2 | 1 | `RawIterHashInner::next` |
| 0.16.1 | 102 | 5 | 4 | `RawIterHashIndices::next` |

Guest attempt `3YWB4a` added hashbrown 0.15.5 with 76 objects.
All 70 previous archives were retained, including scoped-tls.
Cargo reported 71 target archives across 66 names with six cache hits.
Of these, 40 contained 8,819 objects and 31 contained metadata alone.
The build exited 101 with 115 backend and three platform failures
across 113 crates. No guest compiler was produced. The only change
to the failed units since `VeNsyH` was the 0.15.5 success.

The intermediate archive from `bufiIJ` compiled but faulted while
preparing an unaligned word read. After the direct uninitialized word
return fix, the rebuilt archive passed the linked iterator probes with
synthetic state. See the [implementation notes](RS03.1.md#hash-iterator-group-reads)
for coverage and limits, including the 130 NonNull layouts.

Both surveys (`run.n9725a1z` and `run.u4ntevlo`) matched the existing
15,173-item baseline. Eight survey tests passed. The final gate passed
the host AOM check, 307 linked tests, 118 rejection controls and 41
additional negative cases. QEMU and MCPUR2 each passed seven borrow
faults, 24 returns, 12 heap runs and six heap fault controls.
All 3,274 checksums verified.

At this checkpoint, `RawTableInner::ctrl` was the only remaining
0.16.0 failure. The first 0.16.1 failure was `full_buckets_indices`.
The subsequent control pointer work resolves both.

### Control-byte slices

Two independent replays agreed on all 85,849 items. Only the three
`RawTableInner::ctrl_slice` failures changed. All three now lower.
All 341 original record callers still lower and std is unchanged.
The [implementation notes](RS03.1.md#control-byte-slices-and-nonnull-layouts)
describe the linked checks and the NonNull size and alignment survey.

| Focused hashbrown version | Items | Failed before | Failed after |
| --- | ---: | ---: | ---: |
| 0.15.5 | 76 | 2 | 1 |
| 0.16.0 | 84 | 3 | 2 |
| 0.16.1 | 102 | 6 | 5 |

The same diagnostic in thorin-dwp occurs while adding a control
offset to a new allocation. It needs the allocation bounds and
offset relationship. In tracing-subscriber, `RawIterRange::next_impl`
casts a read-only cursor for a group load. It needs the remaining
range and alignment. Neither uses the new slice constructor path.
Both focused profiles, type-map and scoped-tls retained their
previous results.

Guest attempt `VeNsyH` changed only the three hashbrown first errors
relative to `jSdPmq`. Each still reports an invalid raw cast argument,
now in a different method. The 0.15.5 unit reaches
`RawIterHashInner::next`, 0.16.0 reaches `RawTableInner::ctrl` and
0.16.1 reaches `RawTableInner::full_buckets_indices`. The 0.15.5
iterator is the only remaining failure in that focused profile.
Trace its cursor and group load next and compare with 0.16.0 and
tracing-subscriber before sharing a fix.

The build exited 101 with 116 backend and three platform failures
across 113 crates. Std still stops at the protected trait object in
`forget`. All 70 target archives across 65 names were retained,
including scoped-tls and six cache hits. The same 39 archives contained
8,743 objects and 31 were metadata-only. No guest compiler was built.
The diagnostic family totals in the preceding checkpoint remain valid.

Both surveys (`run.i7r5heil` and `run.ojih6_mh`) matched the existing
15,173-item baseline. The first linked run exposed an unavailable
debug panic dependency in the new fixture. Moving the fixture into
the existing NonNull group resolved it. The full rerun passed the host
AOM check, 305 linked tests, 118 rejection controls and 41 additional
negative cases. Eight survey tests passed. Both QEMU and MCPUR2 passed
seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,264 checksums verified.

### Rehash callbacks and scoped-tls

Two independent replays agreed on 85,849 items. The
[callback and capture changes](RS03.1.md#rehash-callbacks-and-scoped-tls)
recovered 30 items with no regressions or other diagnostic changes.
All 341 original record callers still lower. Scoped-tls now lowers
all 15 items, bringing the clean profile count to 29. Std is unchanged.

The five focused profiles gained 12 items. Nine `reserve_rehash`
instances had reported a missing typed formatter. The tenth, in
thorin-dwp, passes no destructor and had reported missing opaque
NonNull authority. The remaining gains were the reset closure in
scoped-tls and a `CloseGuard` closure in tracing-subscriber.
Two thorin-dwp relocation closures advanced to an unknown stack
value at `ss2+0`. Only type-map and scoped-tls are in both surveys,
so three of the 12 gains also count toward the 30 above.

| Guest crate | Rehash calls recovered | Guest result |
| --- | ---: | --- |
| intl-memoizer | 1 | Copy into read-only input in `ptr::write` |
| thorin-dwp | 2 | Invalid raw cast in `RawTableInner::new_uninitialized` |
| tracing-subscriber | 5 | Invalid raw cast in `RawIterRange::next_impl` |
| type-map | 2 | Mismatched slice argument in `RawTableInner::new_uninitialized` |
| scoped-tls | 0 | New archive with 15 Anka objects |

Compared with `OQddyO`, guest attempt `jSdPmq` gained
`libscoped_tls-88fa34ea45d7b718.rlib` without losing any archives.
Cargo reported 70 target archives across 65 names, including six cache
hits. Inspection found 8,743 objects in 39 archives and 31 metadata-only
archives. A linked probe of the new archive restored the saved pointer
and rejected an undersized cell. Only the five guest results above
changed. The build exited 101 with 116 backend and three platform
failures across 113 crates. Std still stops at the protected trait
object in `forget`. No guest compiler was produced.

Survey `run._aobtefy` matched the 15,173-item baseline exactly. The
host AOM check, eight survey tests, 304 linked tests, 118 rejection
controls and 41 additional negative cases passed. QEMU and MCPUR2
each passed seven borrow faults, 24 returns, 12 heap runs and six
heap fault controls. All 3,258 checksums verified.

#### Priorities at `2b10779`

Start with `RawTableInner::ctrl_slice` in three hashbrown units.
Compare its pointer source and bounds with thorin-dwp and
tracing-subscriber before sharing a raw cast fix. Type-map reaches
the same method as thorin-dwp with a different slice diagnostic.
Separately trace `ptr::write` in five crates. Three reject a store
and two reject a copy into a read-only input. Preserve the distinction
between destination write permission and record layout.

| First diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Record fields and sizes | 11 | 11 | 13 |
| Borrow and pointer provenance | 10 | 10 | 36 |
| Raw access and writes | 10 | 12 | 35 |
| Record copy and initialization | 10 | 11 | 20 |
| Constant allocations | 9 | 9 | 44 |
| Static storage | 8 | 8 | 61 |
| Slice arguments | 8 | 8 | 15 |
| Definition ABI | 7 | 7 | 78 |
| Direct call ABI | 7 | 7 | 53 |
| Record argument layouts | 7 | 8 | 7 |
| Slice results and control flow | 6 | 6 | 11 |
| Stack and control flow | 6 | 6 | 9 |
| Dynamic dispatch and formatting | 4 | 4 | 41 |
| Instruction and frame limits | 4 | 4 | 7 |
| Platform adapters | 3 | 3 | 0 |
| NonNull backing | 2 | 3 | 45 |
| Slice used as scalar | 2 | 2 | 10 |
| Zero-sized references | 0 | 0 | 14 |
| TLS accessor ABI | 0 | 0 | 1 |
| Total (distinct names) | 113 | 119 | 500 |

### Optional string arguments

Two independent replays matched on all 85,849 items. The
[nullable string change](RS03.1.md#optional-string-arguments) recovered
29 items, including the std `and_then` that returns a demangled name.
No previously lowered item failed and no other first diagnostic changed.
All 341 original record argument callers still lower.

The four focused profiles recovered six calls without regressions.
Three in getopts and one in rustc_graphviz are represented in the
121 profiles. The fluent-syntax and serde calls were verified separately.
The caller in fluent-syntax that passes its option to `and_then` also
still lowers. The owned `Arc<str>` mapper in regex-automata keeps its
previous ABI.

| Guest crate | Recovered methods | Next guest diagnostic |
| --- | --- | --- |
| fluent-syntax | `and_then` | Missing typed formatter for `ErrorKind` |
| getopts | `map_or_else`, two `map` calls | Copy into read-only input in `ptr::write::<OptGroup>` |
| rustc_graphviz | `map_or_else` | Invalid raw cast in `Vec::<u8>::extend_trusted` |
| serde | `map_or` | Unsupported store in `ptr::write::<Content>` |

Guest attempt `OQddyO` exited 101. Compared with `AehEP1`, only these
four first errors changed. Slice argument failures fell from 11 crates
to seven. Both runs had 117 backend and three platform failures across
the same 114 names. The first std failure remains the protected trait
object in `forget`. No guest compiler was produced.

The same 69 Cargo target archives succeeded across 64 library names,
including six cache hits. Archive inspection found 8,728 Anka objects
in 38 archives. The remaining 31 carried only metadata. No archive
filenames were gained or lost.

Survey `run.ftd3_3xb` and final-source survey `run.plv9x1d7` agreed on
all 15,173 outcomes. Only the recovered std failure was removed from
the baseline. Eight survey tests, 302 linked tests, 118 rejection
controls and 41 additional negative cases passed. QEMU and MCPUR2 each
passed seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,249 checksums verified.

#### Priorities at `6764aba`

Trace the missing typed formatter in the four `RawTable::reserve_rehash`
callers in intl-memoizer, thorin-dwp, tracing-subscriber and type-map.
Compare their real formatter signatures before sharing a fix. Three
other crates have the same diagnostic in `new_debug` or `new_display`.
Separately, compare the unsupported stores in `ptr::write` for serde,
fluent-langneg and rustc_arena. The getopts failure concerns destination
write permission and needs separate evidence.

| First diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Record fields and sizes | 11 | 11 | 13 |
| Borrow and pointer provenance | 10 | 10 | 36 |
| Constant allocations | 9 | 9 | 44 |
| Record copy and initialization | 9 | 10 | 20 |
| Static storage | 8 | 8 | 61 |
| Dynamic dispatch and formatting | 8 | 8 | 41 |
| Raw access and writes | 8 | 10 | 35 |
| Definition ABI | 7 | 7 | 78 |
| Direct call ABI | 7 | 7 | 53 |
| Slice arguments | 7 | 7 | 15 |
| Record argument layouts | 7 | 8 | 7 |
| Slice results and control flow | 6 | 6 | 11 |
| Stack and control flow | 6 | 6 | 9 |
| Instruction and frame limits | 4 | 4 | 7 |
| NonNull backing | 3 | 4 | 45 |
| Platform adapters | 3 | 3 | 0 |
| Slice used as scalar | 2 | 2 | 10 |
| Zero-sized references | 0 | 0 | 14 |
| TLS accessor ABI | 0 | 0 | 1 |
| Total (distinct names) | 114 | 120 | 500 |

### Thread-local access

Two independent replays agreed on all 85,849 items. The
[accessor change](RS03.1.md#thread-local-access) recovered 64 of 69
`LocalKey::try_with` instances, including eight in std. No item
regressed and all 341 original record argument callers still lower.
Three function-pointer callbacks remain rejected. Two `LocalKey<u8>`
cases now report an unsupported conversion or callback.

Focused before/after replays covered nine instances across the five
requested crates. All nine previously failed at the indirect call and
now lower. The 121 profiles include four of these gains. The focused
counts are separate from the totals above.

| Guest crate | Recovered callers | Next guest diagnostic |
| --- | ---: | --- |
| scoped-tls | 1 | Opaque NonNull byte access in `Reset::drop` closure |
| stacker | 1 | Invalid block argument home in `LazyStorage::get` |
| thread_local | 2 | Unsupported static in `THREAD_GUARD` |
| tracing | 4 | Unsupported static `dispatcher::SCOPED_COUNT` |
| tracing-tree | 1 | Expected descriptor cursor in `Vec::<&str>::extend_desugared` |

Guest attempt `AehEP1` exited 101. Compared with a fresh `eb583f7`
run (`qxNmua`), only these five first errors changed. Both attempts
reported 117 backend and three platform failures across the same
114 crate names. The first std failure remains the protected trait
object in `forget`. No guest compiler was produced.

| Guest successes | Baseline | Current |
| --- | ---: | ---: |
| Target archives reported by Cargo | 69 | 69 |
| Distinct target library names | 64 | 64 |
| Cached archives included above | 6 | 6 |
| Archives with Anka objects | 38 | 38 |
| Metadata-only archives | 31 | 31 |
| Anka object members | 8,728 | 8,728 |

The sets of archive filenames matched. We checked archive headers
and member formats. A successful library unit does not imply that all
configurations of that crate built or that the code ran.

Survey `run.ifdvsth6` passed all 15,173 inventory checks. Only the
eight recovered std failures were removed from the baseline. Eight
survey tests, 301 linked tests, 118 rejection controls and 41 additional
negative cases passed. QEMU and MCPUR2 each passed seven borrow faults,
24 returns, 12 heap runs and six heap fault controls. All 3,236
checksums verified.

#### Priorities at `3cda680`

Start with the four `Option<&str>` argument failures in fluent-syntax,
getopts, rustc_graphviz and serde. Check whether the same producer loses
the guarded slice root and length. Preserve the absent case and the
logical bounds. The broader slice argument family covers 11 crates.
For a focused follow-up, scoped-tls has just one remaining failure in
its separate replay. Check the protected backing of the reset closure
before permitting its NonNull access.

| First diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Slice arguments | 11 | 11 | 16 |
| Record fields and sizes | 11 | 11 | 13 |
| Borrow and pointer provenance | 10 | 10 | 36 |
| Constant allocations | 9 | 9 | 44 |
| Static storage | 8 | 8 | 61 |
| Record copy and initialization | 8 | 9 | 20 |
| Definition ABI | 7 | 7 | 78 |
| Direct call ABI | 7 | 7 | 53 |
| Dynamic dispatch and formatting | 7 | 7 | 41 |
| Raw access and writes | 7 | 9 | 35 |
| Record argument layouts | 7 | 8 | 7 |
| Slice results and control flow | 6 | 6 | 11 |
| Stack and control flow | 6 | 6 | 9 |
| NonNull backing | 3 | 4 | 45 |
| Instruction and frame limits | 3 | 3 | 7 |
| Platform adapters | 3 | 3 | 0 |
| Slice used as scalar | 2 | 2 | 10 |
| Zero-sized references | 0 | 0 | 14 |
| TLS accessor ABI | 0 | 0 | 1 |
| Total (distinct names) | 114 | 120 | 501 |

### Predicate searchers

Two independent replays agreed on all 85,849 items. Six previously
rejected callers now lower in annotate-snippets (two), getopts,
pulldown-cmark, rustc_apfloat and wasmparser. All other outcomes and
first errors matched. All 341 original record argument callers still
lower. Separate before/after replays of four additional profiles
found two more gains in fluent-langneg and fluent-syntax. These are
outside the 121-profile totals.

The [searcher fix](RS03.1.md#predicate-searchers) passed the unchanged
15,173-item gate in `run.1cgxp4n7`. Eight survey tests, 300 linked tests,
118 rejection controls and 40 additional negatives passed. QEMU and
MCPUR2 each passed seven borrow faults, 24 returns, 12 heap runs and
six heap fault controls. All 3,225 checksums verified.

Guest attempt `u0ZbqG` exited 101. Compared with `oY0ZsK`, record
argument mismatches fell from 12 units across 11 crates to eight
units across seven. Four crates advanced to new first errors.

| Crate | Next blocker |
| --- | --- |
| fluent-langneg | Unsupported store in `ptr::write::<LanguageIdentifier>` |
| fluent-syntax | Slice argument in `Option::<&str>::and_then` |
| getopts | Slice argument in `Option::<&str>::map_or_else` |
| rustc_apfloat | Exposed reference cell reload in `to_writer` |

The same 114 crate names still account for 117 backend and three
platform failures. The first std blocker remains the protected trait
object in `forget`. No guest compiler was produced.

#### Priorities at `eb583f7`

Trace `LocalKey::try_with` in scoped-tls, stacker, thread_local,
tracing and tracing-tree. All five report a missing direct borrow
call. Check the closure target, environment lifetime and access mode.
Next compare the four `Option<&str>` slice failures in fluent-syntax,
getopts, rustc_graphviz and serde. Recover the guarded slice and count
from the producer. A coincident pointer-sized value is insufficient.
Neither group is proven to have a single fix.

| First diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Borrow and pointer provenance | 15 | 15 | 45 |
| Slice arguments | 11 | 11 | 16 |
| Record fields and sizes | 11 | 11 | 13 |
| Constant allocations | 9 | 9 | 44 |
| Record copy and initialization | 8 | 9 | 20 |
| Definition ABI | 7 | 7 | 78 |
| Direct call ABI | 7 | 7 | 53 |
| Dynamic dispatch and formatting | 7 | 7 | 41 |
| Raw access and writes | 7 | 9 | 35 |
| Record argument layouts | 7 | 8 | 7 |
| Static storage | 6 | 6 | 61 |
| Slice results and control flow | 5 | 5 | 11 |
| Stack and control flow | 5 | 5 | 9 |
| Instruction and frame limits | 3 | 3 | 7 |
| Platform adapters | 3 | 3 | 0 |
| NonNull backing | 2 | 3 | 45 |
| Slice used as scalar | 2 | 2 | 10 |
| Zero-sized references | 0 | 0 | 14 |
| Total (distinct names) | 114 | 120 | 509 |

### Host macro compatibility

All eight [host macros](RS03.1.md#host-procedural-macros) loaded with
both compilers. Guest attempt `oY0ZsK` reached the backend for all seven
previously blocked crates. The new target archives for ref-cast,
thiserror and zerofrom contain metadata only. The rustc_index archive
contains 23 Anka64 objects. These checks cover archive contents only.

| Crate still failing | First backend error |
| --- | --- |
| serde | Unprotected or mismatched slice argument in `Option::<&str>::map_or` |
| tracing | Expected direct borrow call in `LocalKey::try_with` |
| zerotrie | Expected constant record copy size in `copy_nonoverlapping` |

Four names left the failure list and 21 entered it. Cargo's per-unit
diagnostics matched its summary by crate name. There were 117 backend
failures and three platform failures. No host macro failures remained.
The first std error stayed at the protected trait object in `forget`.
Cargo exited 101 without producing a guest compiler.

Both independent replays agreed on all 85,849 items in the original
121 profiles using regenerated dependency metadata. Rows before the host macro change use
85,848 items. Six extra successful duplicates and five fewer successful
duplicates account for the difference. No distinct name was added or
lost. Failed multiplicities matched by profile and item. Compiler hashes
and item ordering changed, so the comparison cannot distinguish swaps
among duplicates. All matches for the 341 original callers lowered.

Survey `run.fy2c1yaq` passed the reviewed 15,173-item gate. Eight survey
tests, 299 linked tests, 118 rejection controls, 39 additional negatives
and 3,201 checksums passed. QEMU and MCPUR2 each passed seven borrow
faults, 24 returns, 12 heap runs and six heap fault controls.

#### Priorities at `f914d65`

1. Investigate the record argument mismatch in `str::trim_matches`
   with `char::is_whitespace` in fluent-langneg, getopts and rustc_apfloat.
   Compare fluent-syntax's separate end-trimming predicate. The wider
   record argument family affects 12 units in 11 crates. Require exact
   field maps and alias evidence before accepting a conversion.
2. Trace direct closure borrow evidence in `LocalKey::try_with` across
   scoped-tls, stacker, thread_local, tracing and tracing-tree. This
   subset shares a diagnostic within the 14-crate provenance family.

The inventory below records first diagnostics. A shared diagnostic
does not establish that one change will fix every affected crate.

| Diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Borrow and pointer provenance | 14 | 14 | 45 |
| Record fields and sizes | 11 | 11 | 13 |
| Record argument layouts | 11 | 12 | 7 |
| Constant allocations | 9 | 9 | 44 |
| Slice arguments | 9 | 9 | 16 |
| Record copy and initialization | 8 | 9 | 20 |
| Definition ABI | 7 | 7 | 78 |
| Direct call ABI | 7 | 7 | 53 |
| Dynamic dispatch and formatting | 7 | 7 | 41 |
| Raw access and writes | 7 | 9 | 35 |
| Static storage | 6 | 6 | 61 |
| Slice results and control flow | 5 | 5 | 11 |
| Stack and control flow | 5 | 5 | 9 |
| Platform adapters | 3 | 3 | 0 |
| NonNull backing | 2 | 3 | 45 |
| Slice used as scalar | 2 | 2 | 10 |
| Instruction and frame limits | 2 | 2 | 7 |
| Zero-sized references | 0 | 0 | 14 |
| Total (distinct names) | 114 | 120 | 509 |

### Prefix equality

Both independent replays agreed on all 85,848 outcomes and first errors.
Only `<Prefix<'_> as core::cmp::PartialEq>::eq` changed. It now lowers.
All 341 original record argument callers still lower. The [implementation
notes](RS03.1.md#prefix-equality) cover the guarded slice comparisons,
96 linked std cases and the limits of the probe. Anka64 still resolves
slash-separated paths without drive prefixes.

Survey `run.jt_9vlvu` passed the tightened 15,179-item baseline.
All 299 linked tests, 118 rejection controls and 39 additional negatives
passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,201 checksums verified.

Guest attempt `IrOrJ1` exited 101. The same 97 crate names as in
`ay0kzA` accounted for 103 failed compilation units. The first std
diagnostic advanced to `mismatched protected trait object` in `std::core::mem::forget::<Box<dyn Any + core::marker::Send>>`.
No guest compiler was produced.

#### Priorities at `b0c59db`

1. **Match the host macro toolchain.** Seven crates fail on eight
   procedural macro libraries. The bootstrap host accepted all eight
   in isolated metadata imports. Stage 1 rejected each at the metadata
   version check in `rustc_metadata/src/locator.rs`. Both compilers report
   `e7d44143a`, but stage 1 appends `(built from a source tarball)`.
   Build the host libraries and macros with a matching compiler identity.
   Keep the version check and repeat the eight imports before another
   guest build. This reaches ref-cast, rustc_index, serde, thiserror,
   tracing, zerofrom and zerotrie. The apparent file suffix error hides
   the metadata rejection.
2. **Reconcile typed and opaque record arguments.** Seven crates
   (eight units) fail on equal-size record slots. The replay shows
   104-byte searchers in find-msvc-tools, jobserver, rustc-demangle and
   rustc_lexer. Slice fields at 72 and 88 become opaque and scalar
   layouts differ. The 40-byte cases in getopts and rustc_apfloat
   lose a slice at zero. Foldhash loses two at zero and 16.
   Check producer and consumer field maps, tag offsets and writeback
   separately. Equal size cannot authorize a cast.
3. **Recover slice arguments from typed sources.** Seven crates reach
   this diagnostic. Five have opaque byte sources in replay. Start
   with the shared `Option<&str>::map_or_else` pattern in nu-ansi-term
   and rustc_graphviz. Separate ar_archive_writer's zero-sized source
   and unicode-xid's scalar source. Preserve stride, extent and access.
4. **Target complete profiles as well as frequent errors.** The
   unicode-properties and unicode-script profiles have only three
   failures combined. Their 7,440- and 27,036-byte range tables repeat
   nine initialized bytes in each 12-byte row. A third 8,160-byte table
   repeats 33 initialized bytes per 40-byte row. All three are free of
   relocations. Prove padding from layout, preserve initialization masks
   and account for the 4,080-byte aligned literal limit in `driver.rs`.
   For a smaller experiment, the two slice-return failures in
   anstyle-query and unicase are also the sole failures in their profiles.
   Rebuild the guest to measure actual crate completions.

Across all 121 profiles, 156 record-slot failures span 34 profiles and
374 slice-argument failures span 47. Every affected profile has other
diagnostics too. These counts measure exposure, not promised completions.

#### Failure inventory at `b0c59db`

Each failing std item contributes its first diagnostic. For each failed guest
unit, the first error came from Cargo's per-unit diagnostic file written
during the attempt. Counts matched Cargo by crate name. Of the 103
units, 93 failed in the backend, seven during macro loading and three
in platform code. Repeated builds explain why the console printed only
89 backend errors. Crate counts overlap across rows when different
builds of a crate fail for different reasons.

| Diagnostic family | Guest crate names | Guest units | std items |
| --- | ---: | ---: | ---: |
| Borrow and pointer provenance | 12 | 12 | 45 |
| Record fields and sizes | 8 | 8 | 13 |
| Raw access and writes | 7 | 9 | 35 |
| Record copy and initialization | 7 | 8 | 20 |
| Slice arguments | 7 | 7 | 16 |
| Record argument layouts | 7 | 8 | 7 |
| Host macro metadata | 7 | 7 | 0 |
| Definition ABI | 6 | 6 | 78 |
| Constant allocations | 6 | 6 | 44 |
| Static storage | 5 | 5 | 61 |
| Direct call ABI | 5 | 5 | 53 |
| Slice results and control flow | 5 | 5 | 11 |
| Stack and control flow | 4 | 4 | 9 |
| Dynamic dispatch and formatting | 3 | 3 | 41 |
| Platform adapters | 3 | 3 | 0 |
| NonNull backing | 2 | 3 | 45 |
| Slice used as scalar | 2 | 2 | 10 |
| Instruction and frame limits | 2 | 2 | 7 |
| Zero-sized references | 0 | 0 | 14 |
| Total (distinct names) | 97 | 103 | 509 |

The largest guest family groups several independent borrow problems.
Three first errors involve `without_provenance_mut` and three involve
`LocalKey::try_with`. They need different proofs. Platform failures
involve memmap2's missing fourth stub argument, getrandom's absent
target backend and ctrlc's missing Signal implementation.

In std, definition ABI errors split into 55 result, 17 input and six C
ABI cases. Direct calls add 42 result, ten input and one C ABI case.
A diagnostic replay matched the original outcomes. It traced 60 static
storage failures to interior mutability and one to `EMPTY_PANIC`.
The constant allocation failures comprise 23 partially initialized
24-byte allocations with relocations and an uninitialized final word,
two empty allocations and 19 function allocations.
All 16 slice-argument failures involved opaque sources, eight requiring
write access. Five record-slot errors had conflicting equal-size maps.
Two lacked a parent layout for a 56-byte prefix of a 112-byte slot.

### Prefix formatting

Both 121-profile replays agreed on all 85,848 outcomes and first errors.
`<Prefix<'_> as core::fmt::Debug>::fmt` now lowers. No previously
lowered item regressed and all 341 original record argument callers
still lower. The separate `PartialEq::eq` implementation for Prefix
still fails with `slice authority used as integer`.

This change compiles a Rust enum formatter. Anka64 paths still use
`/` and have no drive prefixes. The [implementation notes](RS03.1.md#prefix-formatting) describe the
guarded byte borrow and the limits of the linked std probe.
Survey `run.vz1wyptj` matched the tightened baseline for all 15,179 items.
All 298 linked tests, 118 rejection controls and 38 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,191 checksums verified.

Guest attempt `ay0kzA` exited 101. Per-crate failure counts matched
`k9Wkmg`. The first std error advanced to `slice authority used as integer`
in `std::<Prefix<'_> as core::cmp::PartialEq>::eq`. No guest compiler was produced.

### Reverse filename split

Both 121-profile replays agreed on all 85,848 outcomes and first errors.
Four more std items lower with no regressions. They are
`rsplit_file_at_dot`, its byte-slice `rsplitn` constructor and both
`Option::map` calls that convert byte slices to OsStr. All 341 original
record argument callers still lower.

The [implementation notes](RS03.1.md#reverse-filename-split) describe
the promoted empty slice, iterator bounds and optional results. A linked
std probe passed 17 valid inputs and trapped on both oversized lengths.
Survey `run.l8pr822s` matched the tightened baseline for all 15,179 items.
All 297 linked tests, 118 rejection controls and 37 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,188 checksums verified.

Guest attempt `k9Wkmg` exited 101. Per-crate failure counts matched
`Pla9Ga`. The first std error advanced to `scalar borrow of protected record`
in `std::<Prefix<'_> as core::fmt::Debug>::fmt`. No guest compiler was produced.

### Filename split

Both 121-profile replays agreed on all 85,848 items and first errors.
Three more items lower, with no regressions. They are
`std::split_file_at_dot`, pulldown-cmark’s `starts_html_block_type_6`
and wasmparser’s `is_end_then_eof`. All 341 original record argument
callers still lower. Jiff’s `Header::parse` and wasmparser’s
`read_header_version` still fail. Their first diagnostic changed to
`invalid promoted array comparison`.

The [implementation notes](RS03.1.md#filename-split) cover the promoted
array reference and the inactive length in a tuple result. A linked
probe ran the std function on 13 valid inputs and two invalid lengths.
Survey `run.wpacefpn` matched the tightened baseline for all 15,179 items.
All 295 linked tests, 118 rejection controls and 36 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,175 checksums verified.

Guest attempt `Pla9Ga` exited 101. Per-crate failure counts matched
`ARfmL4`. The first std error advanced to `unsupported constant storage`
in `std::rsplit_file_at_dot`. No guest compiler was produced.

### Root comparison

Both 121-profile replays agreed on all 85,848 items and diagnostics.
Only `std::PathBuf::_push` moved from failed to lowered. All 341 original
record argument callers still lower. Four `object` items now fail on
aggregate argument size and one `serde_json` item on a thin pointer
return. No earlier success regressed.

The [implementation notes](RS03.1.md#root-comparison) describe the
protected tag and the limits of the linked comparison probe.
Survey `run.0fhfhrhe` matched the tightened baseline for all 15,179 items.
All 293 linked tests, 118 rejection controls and 35 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,169 checksums verified.

Guest attempt `ARfmL4` exited 101. Per-crate failure counts matched
`cnavCL`. The first std error advanced to `unsupported constant relocation`
in `std::split_file_at_dot`. No guest compiler was produced.

### Remaining path

Both 121-profile replays agreed on all 85,848 item identities, outcomes
and first diagnostics. Only `Components::as_path` changed from `5f5af57`.
It now lowers. All 341 original record argument callers still lower.
The [implementation notes](RS03.1.md#remaining-path) cover the local
copy, its shared slice and the linked tests.

The 15,179-item survey in `run.v8a4pwox` matched the tightened baseline.
All 292 linked tests, 118 rejection controls and 34 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,163 checksums verified.

Guest attempt `cnavCL` exited 101. Per-crate failure counts matched
`Tgt737`. The first std error advanced to `unsupported constant storage`
in `std::PathBuf::_push`. No guest compiler was produced.

### Component parsing

Both independent 121-profile replays agreed on all 85,848 identities,
outcomes and first diagnostics. Only `Components::parse_next_component`
changed from `59fc3c5`. It now lowers. All 341 original record argument
callers still lower. The [implementation notes](RS03.1.md#component-parsing)
cover the shared field, the tuple join and 18 private parser cases.

The 15,179-item survey in `run.f_mivfsz` matched the tightened baseline.
All 291 linked tests, 118 rejection controls and 33 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,157 checksums verified.

Guest attempt `Tgt737` exited 101. Per-crate failure counts matched
`mAA9HG`. The first std error advanced to `unprotected or mismatched slice argument`
in `std::Components::<'_>::as_path`. No guest compiler was produced.

### Component views

Both 121-profile replays agreed on the identities, outcomes and first
diagnostics of all 85,848 items. Thirteen failures became successes.
No other results changed. All 341 original record argument callers still
lower. The three std gains are `Component::as_os_str`,
`PrefixComponent::as_os_str` and `SymbolName::as_bytes`. The other ten
are accessors in bstr, object, regex_syntax, rustc_demangle and tracing_core.
The [implementation notes](RS03.1.md#component-views) cover the linked
tests of pointer identity, field selection and bounds.

The 15,179-item survey in `run.dhxrpf_v` matched the tightened baseline.
All 290 linked tests, 118 rejection controls and 32 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,154 checksums verified.

Guest attempt `mAA9HG` exited 101. Per-crate failure counts matched
`LKXkEo`. The first std error advanced to `unknown stack value at ss1+8 (8 bytes) in block11`
in `std::Components::<'_>::parse_next_component`. No guest compiler was produced.

### Shared enum tags

Both independent 121-profile replays agreed on all 85,848 item identities,
outcomes and first diagnostics. Only std's `Path::normalize_lexically`
changed from `04cc91a`. It now lowers. All 341 original record argument
callers still lower. The [implementation notes](RS03.1.md#shared-enum-tags)
describe the tag checks, the shared reference join and the linked probe.

The 15,179-item survey in `run.6na9t127` matched the tightened baseline.
All 289 linked tests, 118 rejection controls and 31 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,150 checksums verified.

Guest attempt `LKXkEo` exited 101. Per-crate failure counts matched
`8VXB31`. The first std error advanced to `invalid block argument home`
in `std::Component::<'_>::as_os_str`. No guest compiler was produced.

### Shared slices after a scalar

The two independent 121-profile replays agreed on all 85,848 item
identities, outcomes and first diagnostics. Relative to `3335c83`, only
std's `Path::_with_extension` and `Components::parse_next_component_back`
changed. Both now lower. All 341 original record argument callers still
lower. The [implementation notes](RS03.1.md#shared-slices-after-a-scalar)
cover the layout checks and the limits of the linked probe.

The 15,179-item survey in `run._179xv5p` matched the tightened baseline.
All 288 linked tests, 118 rejection controls and 30 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,146 checksums verified.

Guest attempt `8VXB31` exited 101. Per-crate failure counts matched
`Ww75lP`. The first std error advanced to `opaque NonNull byte access`
in `std::Path::normalize_lexically`. No guest compiler was produced.

### Protected enum distances

Two independent replays agreed on every item, outcome and first diagnostic
across 121 profiles. Ten const pointer instances of `offset_from_unsigned`
now lower in seven profiles, including std's `Component`. There were no
other changes from `4ef5fc2`. All 341 original record argument callers
still lower. The [implementation notes](RS03.1.md#protected-enum-distances)
describe the shared Anka service and the linked std probe.

The 15,179-item survey in `run.maw7id32` matched the tightened baseline.
All 287 linked tests, 118 rejection controls and 30 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,145 checksums verified.

Guest attempt `Ww75lP` exited 101. Per-crate failure counts matched
`DtgL3D`. The first std error advanced to `different slice roots at merge`
in `std::Path::_with_extension`. No guest compiler was produced.

### Shared slice queries

Two independent 121-profile replays matched across all 85,848 items.
Compared with `a53ebb0`, std `Prefix::len` and measureme
`StringComponent::serialized_size` lowered. No other status or first
diagnostic changed. All 341 original record argument callers still
lower. The [implementation notes](RS03.1.md#shared-enum-fields-in-slice-calls)
describe the linked probes and the untested overflow panic.

The 15,179-item survey in `run.l2kepj7_` matched the tightened baseline.
All 286 linked tests, 118 rejection controls and 30 additional negative
cases passed. QEMU and MCPUR2 each passed seven borrow faults, 24 returns,
12 heap runs and six heap fault controls. All 3,143 checksums verified.

Guest attempt `DtgL3D` exited 101. Per-crate failure counts matched
`CECXNE`. The first std error advanced to `incompatible protected cursors`
in `std::core::ptr::const_ptr::<impl *const Component<'_>>::offset_from_unsigned`. No guest compiler was produced.

### Path component names

Both independent replays agreed on all 85,848 item identities, outcomes
and first diagnostics. The only change from `b3425e1` was that
`std::Path::file_name::{closure#0}` lowered. All 341 original record
argument callers still lower. The [implementation notes](RS03.1.md#returning-a-shared-slice-from-an-enum)
cover the type checks and the linked closure probe.

Both 15,179-item surveys (`run.pa9xxqz9` and `run._huzuh1s`) matched
the tightened baseline. All 285 linked tests, 118 rejection controls
and 30 additional negative cases passed. QEMU and MCPUR2 each passed
seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,140 checksums verified.

Guest attempt `CECXNE` exited 101. The per-crate counts matched
`shcdR8`. The first std diagnostic advanced to `unprotected or mismatched slice argument`
in `std::Prefix::<'_>::len`. No guest compiler was produced.

### Pivot and XCOFF record arguments

All 341 original record argument callers now lower. The pivot keeps
the original element addresses. Both XCOFF writers preserve the
mutable section name prefix across the fallible calls. The
[implementation notes](RS03.1.md#pivot-and-xcoff-record-arguments)
cover the exact type checks, private linked probes, substitutes and
execution limits. The full writers have only been lowered.

Two independent replays matched on item identity, status and first
diagnostic across all 121 profiles. Compared with `bfab522`, 54 items
in 13 profiles improved and none regressed. The only other change
was the first error for regex_automata `Compiler::c`, from
`opaque NonNull byte access` to `missing opaque NonNull authority`.
Four std `offset_from_unsigned` instances left the failure baseline
(Box of a sendable FnOnce, OsString, IoSlice and IoSliceMut).

The 15,179-item survey in `run._1v23_ia` matched the tightened
baseline exactly. All 284 linked tests, 118 rejection controls and
30 additional negative cases passed. QEMU and MCPUR2 each passed
seven borrow faults, 24 returns, 12 heap runs and six heap fault
controls. All 3,139 checksums verified.

Guest attempt `shcdR8` exited 101. Compared with `k4HXjw`, the
per-crate failure counts and all 89 first lowering diagnostics
matched after normalizing the attempt path. The first std failure
remains `invalid nullable slice view` in
`std::Path::file_name::{closure#0}`. No guest compiler was produced.

### Archive size hints and caller locations

Of the original 341 record argument failures, 338 lowered at `bfab522`. Both
object `ArchiveSymbolIterator::size_hint` callers passed linked probes
with the real slice helpers and a substitute pointer comparison.
Sharing protected metadata brought wasmparser's `visit_0xfe_operator`
under the standard 1 MiB limit. A separate probe accepted the old
module under Anka's trusted 8 MiB Large profile. Neither admission
test demonstrates execution of that operator.

The [implementation notes](RS03.1.md#archive-size-hints-and-caller-locations)
describe the checks. At this checkpoint the pivot and both XCOFF
writers remained open.

Two independent replays agreed on status and first diagnostic for
all 85,848 items. Three items in three profiles improved. No other
outcome changed. The 15,179-item baseline passed in `run.mbmekvup`.
All 282 linked tests, 118 rejection controls, 30 additional negative
cases, QEMU and MCPUR2 passed. All 3,139 checksums verified.

Guest attempt `k4HXjw` matched `f447aO` on failures per crate
and all 89 first lowering errors after normalizing the attempt path.
The first std failure remains
`invalid nullable slice view` in `std::Path::file_name::{closure#0}`.
The guest compiler did not build.

### Record arguments

Of the 341 original `incompatible record argument` failures across
43 profiles, 335 lowered at `b71385b`, including all five B-tree `drop_key_val`
helpers. Three failed the argument check. Three passed that check
and stopped later. The [implementation notes](RS03.1.md#record-arguments)
describe the outstanding cases and the linked probes.

Both independent replays agreed on all 85,848 statuses and first
diagnostics. We gained 579 successes across 48 profiles with zero
regressions. Another 85 failures changed first diagnostic. Coverage
reached 91.36% overall and 88.08% in std, where 17 more items lower.

| Previous first diagnostic | Newly lowered |
| --- | ---: |
| Incompatible record argument | 335 |
| Scalar borrow of protected record | 71 |
| Missing opaque NonNull authority | 60 |
| Incompatible protected descriptor | 26 |
| Incompatible protected result destination | 16 |
| Other | 71 |

The 15,179-item foundation and std baseline passed in `run.2pgp0d0z`.
All 280 linked tests, 118 rejection controls, 26 additional negative
cases, QEMU and MCPUR2 passed. All 3,139 checksums verified.

Guest attempt `f447aO` matched the failure counts per crate from
`RDjRzq`. The first std lowering failure is now `invalid nullable slice view`
in `std::Path::file_name::{closure#0}`. The build did not produce a guest compiler.

### Scalar references

All 314 original `missing or incompatible scalar reference` cases
across 39 profiles now emit modules. No item in the new survey reports
that diagnostic. Both replays agreed on the status and first diagnostic
of all 85,848 items. We gained 372 successes across 42 profiles with
zero regressions. Another 26 failures changed first diagnostic.
Coverage reached 90.68% overall and 87.70% in std, where 19 more
items lower.

| Previous first diagnostic | Newly lowered |
| --- | ---: |
| Missing or incompatible scalar reference | 314 |
| Invalid mutable aggregate reborrow | 24 |
| Mutable raw argument requires writable storage | 10 |
| Invalid protected load | 9 |
| Unprotected record field | 7 |
| Other diagnostics | 8 |

The [implementation notes](RS03.1.md#scalar-references) cover the
caller and callee checks. Additional simulator probes exercised 94 of
the 314 modules. The other 220 have lowering evidence only.

| Linked caller | Modules | Checks |
| --- | ---: | --- |
| `NodeRef::clear_parent_link` | 4 | Heights 0, 1 and 3, null pair, other tag, parent index and node length |
| `ptr::write` | 78 | Scalar and indirect inputs, destination fields and following byte |
| Mutex `guard_lock` and shared `Borrow::borrow` | 8 | Original allocation aliases with a decoy in the other slot |
| `Cow<char>::deref` and `BorrowedCursor::ensure_init` | 2 | Both variants, partial and complete initialization |
| Thread packet cleanup | 2 | None discriminant, both cleared tags and an untouched neighboring tag |

The write probes used the real UB flag and alignment helpers with a
test substitute for the precondition check. It checked readability
and the nonzero-sized case. These probes do not establish the behavior
of that helper for invalid inputs. The packet probes used an identity
accessor and a no-op destructor to isolate the final assignment.
The other 14 modules needed no stubs.

The 15,179-item foundation and std baseline passed in `run.a4ncr6s1`.
All 279 linked tests, 118 rejection controls, 26 additional negative
cases, QEMU and MCPUR2 passed. All 3,139 checksums verified.

Guest attempt `RDjRzq` matched all 103 failures across 97 crates
from `0nmcOQ`, including the count for each crate. Three Anka64
diagnostics changed, in std, unicode_script and wasm_encoder.
No guest compiler was produced. The next std blocker at this checkpoint was
`incompatible record argument` in the B-tree `drop_key_val` helper
`Dropper<'_, Option<OsString>>::drop`. That survey had 341 instances
of this diagnostic across 43 profiles, including five in that helper.

### Protected pointer uses

All 241 original `protected pointer used as integer` failures across
38 profiles now lower. A focused replay emitted 241 modules. Both
independent 121-profile replays agreed on status and first diagnostic
for all 85,848 items. Across 48 profiles, 800 previously failing items
now lower, including 25 in std. No success became a failure.
Coverage reached 90.25% overall and 87.28% in std.

| Previous first diagnostic | Newly lowered |
| --- | ---: |
| Protected pointer used as integer | 241 |
| Unprotected record field | 188 |
| Partial protected field | 91 |
| Unsupported call-path opcode store | 56 |
| Mismatched protected trait object | 55 |
| Invalid mixed reference return | 40 |
| Other diagnostics | 129 |

Another 125 items changed first diagnostic and remain failures.
Seventeen now reach `protected pointer used as integer`. Nine
previously stopped at `opaque NonNull byte access` and eight at
`unprotected or mismatched slice argument`. These 17 occur in object
(6), jiff (4), ar_archive_writer (2), wasmparser (2), regex_syntax,
std and tempfile. None belonged to the original 241.

The [implementation notes](RS03.1.md#protected-pointer-uses) cover the
lowering rules and frame budget. Additional simulator probes linked
44 of the original 241 modules. The other 197 have focused lowering
evidence only.

| Linked caller | Modules | Checks |
| --- | ---: | --- |
| `NodeRef::set_parent_link` | 6 | Heights 0, 1 and 3, neighboring tag and halfword, index truncation |
| `expose_provenance` | 18 | Null, base, interior and one-past addresses |
| `as_usize` and `addr` | 3 | Same four address cases |
| Raw pointer `PartialOrd::lt` | 5 | References to null, earlier, equal and later pointer values |
| `NonNull::add` and `offset` | 12 | Element strides 16–56 bytes, one-past and a negative signed offset |

The 15,179-item foundation and std baseline passed in `run.kfdyn_ra`.
All 277 linked tests passed, including the permanent parent-link test.
The 118 rejection controls and separate wrong-type and stale-borrow
fixtures passed unchanged. QEMU and MCPUR2 passed. All 3,139 checksums
verified.

Guest attempt `0nmcOQ` matched all 103 failures across 97 crates
from `YoN68o`, including each crate's count. Eight Anka64 diagnostics
changed, including two gimli instances that now reach
`copy_nonoverlapping` of `MaybeUninit<Abbreviation>`. No guest compiler
was produced. The next std blocker is `missing or incompatible scalar
reference` in `NodeRef::clear_parent_link` with `OsString` keys and
`Option<OsString>` values. The survey has 314 instances across 39
profiles, including four `clear_parent_link` callers.

### Call-path loads

All 272 original `unsupported call-path opcode load` failures across
23 profiles now lower. No new instance appeared in the inventory.
The [implementation notes](RS03.1.md#call-path-loads) describe the
three paths and the linked test fixtures.

| Source of load | Lowered | Exercised in linked probes |
| --- | ---: | ---: |
| B-tree `NodeRef::len` | 78 | 78 |
| Shared `Arc` fields | 6 | 6 |
| Virtual method tables | 188 | 133 |
| Total | 272 | 217 |

The remaining 55 have lowering evidence only. The 133 virtual probes
cover 113 object writers and 20 tracing visitors. The two independent
121-profile runs agreed on status and first diagnostic for all 85,848
items. The final focused replay reproduced all 272 emitted modules
byte for byte after the direct `Fn` rejection check was restored.

There were 279 gains and no regressions. Six additional wasmparser
items and one archive writer item now lower. One wasmparser
`visit_switch` still fails, moving from `unknown formatter vtable`
to `protected pointer used as integer`. Coverage rose to 89.32%
overall and 86.72% in std. The count of clean profiles stayed at 28.

The 15,179-item baseline passed in `run.7sdqownz`. All 276 linked
tests, QEMU, MCPUR2 and 3,139 checksums passed. Guest attempt
`YoN68o` matched the 103 failures across 97 crates from `O36g34`,
including each crate's failure count. No guest compiler was produced.

The only changed Anka64 guest diagnostic was in std. B-tree
`NodeRef::len` now lowers and `NodeRef::set_parent_link` reports
`protected pointer used as integer` for `OsString` keys and
`Option<OsString>` values. The full survey has 241 instances of
this diagnostic across 38 profiles, including six
`set_parent_link` instances.

### Thin pointers

All 168 instances of `missing or incompatible thin pointer` across 38
profiles now lower. The original failures occurred while passing 154
call arguments, handling 11 atomic operands and returning three pointers.
Both independent builds matched on status and first diagnostic for
all 85,848 items. No new instance of this diagnostic appeared.

The 170 gains include two additional `parking_lot` destructors. No
previous success failed. Four `to_writer` instances reached
`unprotected or mismatched slice argument` and remain in the failure
total. Coverage is 88.99% overall and 86.45% in std.

The [linked probes](RS03.1.md#thin-pointers) exercised all nine
`Handle::kv_mut` instances and both std `replace_kv` paths with the real
borrow and replacement helpers. Additional probes covered protected
atomic operands, string slots, null checks and sort cleanup guards.

The 15,179-item baseline passed in `run.wng594s3`. All 275 linked
tests, QEMU, MCPUR2 and 3,138 checksum checks passed. Guest attempt
`O36g34` matched the failed crates and counts from `yLAg5s`. Three
guest diagnostics changed. No guest compiler was produced.

| Guest crate | Newly reached item | Diagnostic |
| --- | --- | --- |
| std | B-tree `NodeRef::len` | unsupported call-path opcode load |
| once_cell | `strict::addr::<Waiter>` | protected pointer used as integer |
| itertools | `Enumerate::try_fold::enumerate` | unprotected thin pointer return |

At this checkpoint the survey contained 272 `unsupported call-path opcode load` failures
across 23 profiles. Of these, 78 were B-tree `NodeRef::len` instances
across ten profiles.

### Direct replacement

All 30 blocked callers across 15 profiles and their 21 distinct
profile-local `core::mem::replace` callees lower. There are no remaining
direct-call ABI failures for that function in this inventory. The four
std callers include both B-tree `Handle::replace_kv` instances.

Both independent replays matched all 85,848 outcomes. The 82 new
successes across 25 profiles include the 30 callers, 44 replacement
definitions and eight more demangler items. No previous success failed.
Another 36 items reached different diagnostics and remain in the failure
count. Coverage is 88.79% overall and 86.25% in std.

The [replacement probes](RS03.1.md#direct-replacement) exercised all 21
replacement definitions from the caller set, 11 raw-pointer Cell callers
and both B-tree handles. The handle probes supplied the two mutable
addresses through a fixture for `kv_mut`.

The 15,179-item baseline passed in `run.cdcc4scc`. All 274 linked
tests, QEMU, MCPUR2 and 3,138 checksum checks passed. Guest attempt
`yLAg5s` matched the failed crates and counts from `DyO9Ge`. Three guest
diagnostics moved past replacement. No guest compiler was produced.

| Guest crate | Newly reached item | Diagnostic |
| --- | --- | --- |
| std | B-tree `Handle::kv_mut` | missing or incompatible thin pointer |
| parking_lot_core | `without_provenance_mut::<()>` | unprotected thin pointer return |
| rustc_arena | `ptr::write::<ArenaChunk>` | unsupported call-path opcode store |

At this checkpoint the survey contained 168 instances of the std diagnostic across 38
profiles. Nine were `Handle::kv_mut` in five profiles, including two in std.


### B-tree initialization and fallible allocation

The independent replays agreed on all 85,848 outcomes. The change added
52 successes across 11 profiles with no regressions or changes to the
remaining diagnostics. Coverage reached 88.70% overall and 86.04% in std.

We traced the rejected argument and callee in all 464 instances of
`mutable raw argument requires writable storage` across 43 profiles.
All 11 `LeafNode::init` instances and 30 Global Box allocations now
lower. Eleven matching parent stores also lower. They previously failed
at a separate store diagnostic. See the [implementation notes](RS03.1.md#b-tree-initialization).

| Remaining writable-storage failures by callee | All profiles | std |
| --- | ---: | ---: |
| Atomic receivers | 131 | 7 |
| Pointer addition, distance or address extraction | 67 | 4 |
| Mutable slices and wide pointers | 45 | 0 |
| Quicksort partition state | 34 | 0 |
| UnsafeCell access | 31 | 10 |
| Raw writes | 30 | 1 |
| Byte swaps and copies | 36 | 0 |
| Hash table control bytes | 12 | 0 |
| Deallocation and ownership recovery | 11 | 1 |
| Other callees | 26 | 5 |
| **Total across 41 profiles** | **423** | **28** |

Of these 423 arguments, 276 came from calls, 96 from entry parameters,
30 from indirect loads and 20 from constant projections. One stack
field had no unique source store. Check the callee's actual use before
granting access. For example, pointer arithmetic needs bounds and
provenance, while atomic accesses also need the requested ordering.

The 15,179-item baseline passed in `run.ybha98pl`. All 273 linked tests,
QEMU, MCPUR2 and 3,138 checksum checks passed. Guest attempt `DyO9Ge`
matched the failed crates and counts from `kDUR31`. Only the std
diagnostic changed. No guest compiler was produced.

At this checkpoint the next std blocker was the call to `mem::replace::<Option<OsString>>`
in B-tree `Handle::replace_kv`. Across the survey, 30 callers in 15
profiles failed at the direct call ABI for `core::mem::replace`, including
four in std. Two of those four were `replace_kv` instances.

### B-tree ascent

Both independent replays matched all 85,848 outcomes. The ascent change
added 65 successes in nine profiles with zero regressions and no changed
diagnostics among the remaining failures. Coverage is 88.64% overall
and 85.95% in std. Of the 365 opaque reads, 27 callers and 27 closures
now lower. The other 11 gains are matching `Option::as_ref` callees.
The [ascent notes](RS03.1.md#b-tree-ascent) describe the checks.

| Remaining opaque reads by pointer origin | All profiles | std |
| --- | ---: | ---: |
| Entry argument | 78 | 3 |
| Call result | 77 | 4 |
| Indirect load | 65 | 1 |
| Stack field without a unique direct store | 39 | 4 |
| Computed projection | 29 | 0 |
| Constant projection | 23 | 0 |
| **Total** | **311** | **12** |

The final foundation and std survey (`run.eejjjzvm`) matched the
15,179-item baseline. All 272 linked tests, QEMU, MCPUR2 and 3,138
checksum checks passed. Guest attempt `kDUR31` matched `kxCQGh` in
every failed crate and its failure count. Only the std diagnostic
changed. No guest compiler was produced.

At that checkpoint the next std failure was `mutable raw argument requires writable storage`
in `LeafNode::init`. The replay had 11 such initializers. That diagnostic
appeared 464 times across 43 profiles, including 31 times in std.

### B-tree insertion and removal

The insertion and removal change cleared 24 B-tree callers and one
optional string read. Both replays matched. All 271 linked tests, QEMU,
MCPUR2 and 3,138 checksum checks passed. The first std guest diagnostic
moved from `slice_insert` to `NodeRef::ascend`. There were 365
`opaque NonNull byte access` rejections in 44 profiles.

## Recording a checkpoint

1. Freeze the inputs and use independent backend builds. Match rows by
   profile, codegen unit, item index and item name. Check the complete
   key sets, status and first diagnostic. Report gains, regressions and
   changed diagnostics separately. Rebaseline explicitly if inputs change.
2. Count a profile as clean only if every item lowers. A different first
   error still counts as a failure. This survey measures coverage of the
   captured workload. It cannot estimate the percentage of work remaining.
3. Run `python3 -Bu scripts/check-rs03.py` and then
   `(cd target/rs03 && shasum -a 256 -c SHA256SUMS)`. Record the linked
   test count and both machine results. Retain runtime and negative tests.
4. Repeat the guest build. Count every Cargo failure and distinct failed
   crate in its build log. Compare diagnostics by crate and item. Note
   any newly reached dependencies. Add a row above with the source
   revision or an explicit working-tree label.

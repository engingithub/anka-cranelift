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

| Source checkpoint | Lowered / 85,848 | Failed | Clean profiles / 121 | std lowered / 4,464 | Guest failures / crates |
| --- | ---: | ---: | ---: | ---: | ---: |
| `3f71bb9` overlapping moves | 76,004 | 9,844 | 28 | 3,822 | 103 / 97 |
| `03139c0` insertion and removal | 76,029 | 9,819 | 28 | 3,828 | 103 / 97 |
| `fdd7122` B-tree ascent | 76,094 | 9,754 | 28 | 3,837 | 103 / 97 |
| Working tree after `fdd7122` · node initialization | 76,146 | 9,702 | 28 | 3,841 | 103 / 97 |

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

The next std blocker is the call to `mem::replace::<Option<OsString>>`
in B-tree `Handle::replace_kv`. Across the survey, 30 callers in 15
profiles fail at the direct call ABI for `core::mem::replace`, including
four in std. Two of those four are `replace_kv` instances.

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

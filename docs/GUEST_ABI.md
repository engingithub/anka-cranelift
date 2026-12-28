# Anka64 guest compiler ABI survey

## Baseline at 93547af

The PAT1 guest build reached 152 target crate configurations during a
Cargo retry. The diagnostic backend counted 85,848 mono items across
121 configurations. Another 21 contained no items. Ten stopped before
code generation. Seven failed to load host macro crates. The other
three were getrandom (missing backend), memmap2 (argument count) and
ctrlc (missing platform implementation).

| First outcome per item | All profiles | B-tree subset |
| --- | ---: | ---: |
| Lowered | 40,942 | 238 |
| Definition ABI | 39,206 | 3,360 |
| Call ABI | 1,785 | 128 |
| Lowering | 3,755 | 32 |
| Static storage | 158 | 0 |
| Unresolved import | 2 | 0 |
| Total | 85,848 | 3,758 |

The most common rejected definition shape takes one direct 64-bit
pointer and returns another (5,128 items). Pointer to unit follows
at 3,529. The former includes both transparent wrappers and projections
from borrowed records. A cast can preserve a pair. A projection needs
the actual tagged field location. A Rust pointer-shaped lane alone
does not establish either property.

The first std blocker, `NodeRef::fix_node_through_parent`, takes
a pointer and height as a pair plus an ignored allocator. Its result
is an indirect 24-byte value. It needs separate aggregate handling.

## Counting method

Capture target rustc invocations from the private Cargo workspace in
`scripts/build-rustc-anka64.sh --guest` through its rustc wrapper.
Keep the working directory, feature flags, extern paths, target,
codegen units and Cargo build environment, including STD_ENV_ARCH.
Replay with the disposable `anka_survey` backend in a temporary output
directory, omitting JSON diagnostics. Parse each complete diagnostic
stream with `scripts/survey-rustc-anka64.py`. Compare by Cargo profile,
codegen unit and item index, verifying the Rust item name. Cargo may
schedule different downstream jobs after a failure, so use a fixed
capture for comparisons.

Count distinct Cargo configurations separately, including repeated
versions or feature selections. The B-tree filter matches `btree::`
or the whole names NodeRef, BTreeMap, BTreeSet, LeafNode and InternalNode
in the item, failed callee or reported signature. It includes helpers
instantiated on tree types. A successful isolated lowering may still
depend on a failing callee. Only the first diagnostic per item is counted.

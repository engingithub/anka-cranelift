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

## Protected pointer transport

The [per-profile comparison](guest-abi.csv) uses the same 85,848 items
on both sides. The 57 profiles with gains account for 3,563 additional
lowerings. No previously successful item failed. The subsets overlap.

| Scope | Before | After | Gained | Remaining |
| --- | ---: | ---: | ---: | ---: |
| Entire capture | 40,942 | 44,505 | 3,563 | 41,343 |
| std | 1,485 | 1,673 | 188 | 2,791 |
| B-tree subset | 238 | 694 | 456 | 3,064 |
| B-tree subset of std | 25 | 68 | 43 | 370 |

The following methods have one direct pointer argument and a direct
pointer result, including cases with a hidden caller location. All
5,953 such definitions in the capture lowered. This narrower check
excludes fat pointers, additional operands and indirect results.

| Methods | Captured | Newly lowered |
| --- | ---: | ---: |
| NonNull cast, as_ptr, from_mut, from_ref, new_unchecked | 2,494 | 581 |
| Unique cast, as_ptr, as_non_null_ptr, new_unchecked | 732 | 732 |
| RawVec and RawVecInner ptr, non_null | 895 | 749 |
| Vec as_ptr, as_mut_ptr and VecDeque ptr | 498 | 373 |
| MaybeUninit as_ptr, as_mut_ptr, assume_init_mut | 325 | 181 |
| NodeRef as_leaf_ptr, as_internal_ptr | 109 | 109 |
| Raw pointer cast | 900 | 128 |

The backend reuses protected pair moves and tagged record loads.
Rust's logical pointer field and its 16-byte tagged cell have different
offsets. For example, NodeRef's only tagged cell starts at byte 16.
Vec's starts at byte 32. The linked vector test reads through that cell.
The NonNull test casts a six-byte window through a type containing
an 8192-byte field and a pointer. It permits byte five and rejects
indices six and usize::MAX.

Tree navigation and mutation still require additional ABIs. Among the
remaining tree-related items are 119 named len, 78 key_area_mut and
78 val_area_mut. These method names group candidates for inspection.
They do not establish a common cause.

For the before/after table the B-tree subset is fixed using the baseline.
Filtering the new diagnostics from scratch finds 3,071 outstanding
matches because later call failures can reveal additional tree types.
Four instances of fix_node_through_parent still fail.

Across all profiles, the largest remaining definition shape takes a
single pointer and returns unit (3,529 failures). Of these, 1,923 item
names begin with `drop_in_place::<`. Survey the required destructor calls
and field layouts before sharing any drop implementation.

## Verification at d732abd

The guest retry still stopped in std at fix_node_through_parent.
The 107 failed crate builds in this retry include downstream failures.
The independent core, compiler_builtins, compiler_builtins_mem and
alloc surveys lowered all 10,715 items. The linked suite passed 211
tests, including the vector and bounds cases. The existing standalone
QEMU and MCPUR2 replays passed. The guest metadata consumer, 501 guest
library objects and 2,624 checksums passed as well.

Anka at 27a94b0 supplies the PMOV and PLOAD operations in
`src/anka64/isa.rs`. AnkaCC's q61 and q62 in
`userspace/system/compiler/ankacc2_stage3.c` save and restore protected
pointer cells. Rust uses the same instructions with its own record
offsets and cursor metadata. No sibling changes were required.

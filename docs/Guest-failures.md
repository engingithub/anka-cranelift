# Native dependency failure inventory

Baseline 82804c7, 121 profiles, 85,848 definitions and statics.
Run `python3 scripts/group-guest-failures.py path/to/items.csv` on one
or more disjoint survey files. An item contributes only its first blocker.
The type families are ordered triage hints. For example, a Result holding
a Vec counts with enums. A family total is an upper bound on candidates
to inspect, not a prediction that one patch fixes every entry.

| First stopping point | Count |
| --- | ---: |
| Definition signature | 31,907 |
| Callee signature | 2,063 |
| Import without a recognized Rust signature | 2 |
| Body lowering | 4,540 |
| Static | 158 |
| Total | 38,670 |

| Signature family | Count |
| --- | ---: |
| Try branch and residual conversion | 1,800 |
| Other Result, Option and ControlFlow signatures | 10,754 |
| Collection and owner descriptors | 6,121 |
| Raw and non-null pointers | 3,969 |
| Other indirect results | 2,674 |
| Other direct or ignored lanes | 1,875 |
| Slices and arrays | 1,860 |
| Closure environments | 1,826 |
| Iterator state | 1,434 |
| B-tree nodes and handles | 716 |
| Other scalar pairs | 350 |
| Storage wrappers | 300 |
| Other indirect inputs | 293 |

For the largest signature group, the Rust ABI alone describes the lane
widths but does not identify active enum fields or the protected cells
for each variant. The backend specializes a few allocator errors. The
first common operation to address is Rust's question mark operator.
There are 891 branch and 909 residual failures, including 11 calls.
Converting an error can require a user-defined From implementation.
Moving bytes is valid only when the payload conversion is an identity
and the discriminant and protected cell layout are accounted for.

Once signatures are accepted, a separate set of failures occurs inside
the generated body. The two largest diagnostics are opaque NonNull byte
access (1,612) and using a protected pointer as an integer (499). These
typically need a typed projection or pointer operation. Granting blanket
byte access would lose the distinction between data and authority.

Of the 158 static failures, 108 require fixed immutable storage. The two
unresolved imports stop at direct call ABI classification. These require
separate constant storage and import work.

## First replay after Try lowering

The same 85,848 items across all 121 profiles now yield 48,936 successes
and 36,912 failures. Comparing profile, codegen unit, index and item name
shows 1,758 newly lowered definitions and zero regressions.

| Operation | Original failures | Newly lowered | Remaining |
| --- | ---: | ---: | ---: |
| Try::branch definitions | 880 | 880 | 0 |
| FromResidual definitions | 909 | 878 | 31 |
| Calls to Try::branch | 11 | 0 | 11 |

The remaining 31 definitions convert between different error types. They
need actual From dispatch. All 11 callers passed signature classification
and stopped later in body lowering. Five need formatter vtables, four need
NonNull authority or projection, one needs a record slot and one a load.
The remaining first blockers are 30,149 definitions, 2,052 calls, two
imports, 4,551 body failures and 158 statics.

Five regex_automata definitions needed rustc's 128-bit niche encoding.
The emitter writes both halves, moves logical bytes separately and uses
PLOAD/PSTORE for protected cells. Caller-owned indirect records use a
constant-size frame. Their physical span is bounded by signed 18-bit
displacements, so the 4 KiB local frame limit stays unchanged. The linked
large-record test checks both halves and dereferences a cell at offset 4096.

The largest single body diagnostic is now opaque NonNull byte access
(1,613). The fallback in compiler/rs02/calls.rs recognizes a restricted
offset-zero borrow. General field loads need the receiver's typed layout
and access bounds. Of 326 Vec receiver failures, 208 occur in len and
111 in as_slice. These two projections account for 319 of the 326.

## Diagnosis at 2270be6

Each of the 36,912 failures in the same 121 profiles has one first
diagnostic. The survey classifier now recognizes all observed diagnostic
categories. Unfamiliar diagnostics still land in unclassified. The category
is evidence of where the backend stopped, not proof that a single change
can fix a whole family.

| First diagnostic | Items | What the backend needs |
| --- | ---: | --- |
| Rust or C ABI | 32,201 | Represent the return (22,009), inputs (10,182) or C boundary (10) |
| Protection | 3,897 | Prove field offsets, provenance, access rights or borrow lifetimes |
| Storage | 453 | Materialize constants (295 body failures) and 158 statics |
| Instruction | 178 | Lower the rejected opcode or wide operation |
| Control flow | 94 | Assign compatible homes to block arguments |
| Stack | 76 | Track stack values and local copies |
| Recursive import | 7 | Resolve the recursive dependency |
| Resource | 3 | Fit the frame or other bounded resource |
| Unresolved import | 2 | Recover the callee ABI from a CLIF-only import |
| Caller location | 1 | Preserve the implicit caller argument |

The largest individual protection diagnostic is opaque NonNull byte
access (1,613). The raw and non-null signature family has 3,969 entries.
Both involve pointers, but a pointer can be passed without knowing how
to load its pointee. That distinction makes slice metadata a tractable
first step across several families, including collection and enum types.

The 158 statics comprise 108 fixed immutable storage requirements,
47 unsupported static definitions and three nested allocations.
The classifier checks static diagnostics before matching words such as
span and escape in symbol names.

## Protected pointer and slice replay

The original classifiers required a plain element layout for ordinary
slice loads. Types containing pointers failed that test even when the
operation only moved the data pointer and element count. The fallback in
`compiler/rs02/driver.rs` now carries a protected pointer in R0:R1 and
an unscaled count in R2. Wide casts require integer metadata and discard
only that metadata. A vtable cannot serve as a count.

Raw slice construction does not touch the elements. A length of
`usize::MAX` is valid raw metadata and cannot authorize a load. The linked
`parts` fixture tests zero, one, 4,097 and the maximum count and reads the
original data through the returned pair. Reference construction retains
Rust's validity checks. Only its nested check can receive the opaque
address as a zero-width pointer. No stack limit or Fabric permission
changed.

| Operation | Newly lowered definitions |
| --- | ---: |
| from_raw_parts and from_raw_parts_mut | 468 |
| slice_from_raw_parts and slice_from_raw_parts_mut | 264 |
| as_ptr and as_mut_ptr | 224 |
| cast | 172 |
| len and metadata | 159 |
| from_ref and from_mut | 108 |
| Total | 1,395 |

All 85,848 identities matched by profile, codegen unit, index and symbol.
Of the 48,936 previous successes, all still lower. The replay reached
50,331 successes and 35,517 failures. The gains span 45 profiles, including
70 definitions in std. The original family labels for those successes
were pointers (1,164), owners (167) and enums (64).

There are now 28,752 definition failures, 2,050 calls, two unresolved
imports, 4,555 body failures and 158 statics. Of the changed failures,
73 Vec destructors now need slice drop glue. Two mutable slices of
string references still need a compatible protected descriptor. Two
other callers reached NonNull access or authority checks. None of these
77 items count as successes.

### Repeated result layouts

Run `python3 scripts/group-guest-failures.py --by-result path/to/items.csv`
on disjoint profiles to rank the 20,712 rejected returns independently
of argument types. Keeping the profile and ABI layout in the key avoids
merging different crates' types named Error.

| Profile | Return type | Layout | Failures |
| --- | --- | --- | ---: |
| wasmparser | Operator | indirect, 48 bytes, alignment 8 | 726 |
| jiff | error::Error | pointer | 489 |
| jiff | Result<(), error::Error> | integer and pointer | 283 |
| std | Result<(), io::Error> | pointer | 248 |

The Operator group splits evenly between OperatorFactory and its
FrameStackAdapter, with 363 methods each. The shared return layout is
a candidate for variant-aware indirect returns. Each visitor still
needs its actual payload and control flow lowered. The largest body
diagnostic is opaque NonNull byte access (1,614), including 208 Vec::len
and 112 Vec::as_slice failures.

### Validation boundaries

The unoptimized core, compiler_builtins, compiler_builtins_mem and alloc
surveys still lower all 10,715 items. A separate debug probe linked
shared and mutable reference constructors with unoptimized core providers
and trap handlers for panic imports. Counts zero and one succeeded and
the maximum count faulted with Rust precondition checks enabled.

An extra single-codegen-unit build of core with `-O` stopped at
`core::ptr::align_offset::<u8>` with `nonconstant pointer alignment mask`.
This configuration is outside the survey counts. The replay does not
establish that every crate links or that the guest compiler builds.

## Ranking the 35,517 failures at 6782875

Of 85,848 surveyed items, 50,331 lowered. Counting each failure once
by first stopping point gives 28,752 rejected definitions, 2,050
rejected callees, two unresolved imports, 4,555 body failures and
158 statics. Of the 30,802 rejected signatures, 20,712 failed on
the result, 10,080 on the inputs and 10 on the C calling convention.

Run `python3 scripts/group-guest-failures.py --by-return-mode path/to/items.csv`
to group rejected results by rustc pass mode across profiles. This
view cuts across type names. Do not add it to the signature family
counts.

| Return mode | Rejected results |
| --- | ---: |
| Indirect | 10,427 |
| Direct | 5,773 |
| Pair | 4,492 |
| Cast | 20 |

The indirect group includes 3,244 Result, 902 Option, 841 Vec and
726 wasmparser Operator signatures. The common problem is representing
the caller's output storage when the type can contain protected pointers.
The existing plain aggregate path requires proof that every field is
pointer-free. Existing special cases cover only some record layouts.

The separate 4,555 body failures comprise 3,897 protection failures,
295 constant storage failures, 178 instruction failures, 94 block
argument failures, 76 stack failures, seven recursive imports, three
resource limits and one missing caller location. Within protection,
the two largest messages are opaque NonNull byte access (1,614) and
using a protected pointer as an integer (499).

## Indirect records and enum constructors

The new fallback uses rustc field offsets for indirectly returned named
structs and enums under the Rust ABI. It reserves one protected 16-byte
cell per distinct pointer offset across all variants. The aligned value
and these cells together must fit in 4,080 bytes. Tuples, arrays, unions
and opaque return declarations retain their previous checks.

An enum can place an integer in the same bytes as another variant's
pointer. A single direct MIR constructor assignment proves the active
payload for directly tagged enums. Stores and copies check that payload,
while pointer offsets still come from the full layout shared by the
caller and callee. The constructor clears inactive pointer cells so
reused output storage cannot retain a stale pointer. Without that proof
the compiler checks the full layout. The linked test exercises both
integer forwarding and a protected record copy. Rejection tests cover
ambiguous variants and physical storage overflow.

The adapter path keeps mutable visitor and state references tagged.
For a verified Vec plus scalar state, only the separate scalar can be
reborrowed by this path. This also covers the control stack operations
used by the wasmparser adapters.

| First stopping point | Before | After |
| --- | ---: | ---: |
| Definition ABI | 28,752 | 21,762 |
| Callee ABI | 2,050 | 3,907 |
| Import | 2 | 2 |
| Body | 4,555 | 6,103 |
| Static | 158 | 158 |
| Total failures | 35,517 | 31,932 |

Matching all 85,848 items across 121 profiles gives 53,916 successes,
up 3,585 across 65 profiles with no regressions. Of those gains, 3,441
previously failed on an indirect result and 144 on inputs. All 726
Operator cases lower. The largest gains by profile are wasmparser
(847), regex_automata (462), object (237), jiff (220) and std (207).
Another 3,850 items changed first diagnostic or callee and still fail.
The separate four-profile library survey remains at 10,715/10,715.

The remaining 15,299 rejected results comprise 6,403 Direct, 5,169
Pair, 3,706 Indirect and 21 Cast. Another 10,360 signatures fail on
inputs and 10 on the C calling convention. A focused next target is
jiff's Error (763 Direct results, including 274 callees). Its
Option<Arc<ErrorInner>> representation needs both the null niche and
ownership preserved. The largest individual body diagnostic is opaque
NonNull byte access (1,693).

## Tagged pointer returns from the 31,932-failure baseline

At bd6b9d8, 6,394 of the 6,403 rejected Direct results shared the same
eight-byte pointer representation. The shape covers owners, wrappers
and nullable payloads in otherwise unrelated crates. The existing
NonNull cast path requires the output to retain the first argument's
authority. That rule cannot describe an independent return value such
as a newly constructed None, or a pointer paired with a discriminant.

The fallback runs after the specialized transports. It checks rustc's
scalar lanes against the field offsets of every variant. A Direct
pointer travels in R0:R1. For a mixed pair the integer travels in R2
even when it is the first CLIF lane. The caller saves the pointer in
a protected cell. An opaque pointer can be moved and tested for null
without acquiring permission to read bytes. The zero proof follows an
immutable scalar home through single-write stack slots within a block.
It expires before the backend recycles slots. Nonzero integers and
dynamic integer values cannot supply a tag.

The linked ownerlane fixture moves an Option<Arc<u32>> wrapper through
a call, constructs None and transports Result<(), Error>. It also forwards a raw pointer wrapper and uses a
tagged test cell to verify pointer identity and checks the discriminant.
It does not exercise allocation, reference counts or destruction.
Separate rejection controls cover integer casts and a runtime branch
with only one null arm. A separate test rejects a byte read through
a wrapper without a verified pointee layout.

| First stopping point | Before | After |
| --- | ---: | ---: |
| Definition ABI | 21,762 | 15,981 |
| Callee ABI | 3,907 | 3,995 |
| Import | 2 | 2 |
| Body | 6,103 | 8,843 |
| Static | 158 | 158 |
| Total failures | 31,932 | 28,979 |

The baseline comprised 25,669 ABI rejections, 5,291 protection
diagnostics, 587 storage failures, 181 unsupported instructions,
96 stack failures, 94 control-flow failures, seven recursive imports,
four resource limits, two unresolved imports and one caller-location
failure. The ABI group included 15,299 result failures, 10,360 input
failures and 10 C signatures.

Across the same 85,848 items in 121 profiles, 56,869 lower. All 53,916
prior successes remain successful. The 2,953 gains across 63 profiles
include 1,340 Direct results, 1,081 Pair results, 500 input failures
and 32 bodies. Another 4,455 items have a different diagnostic or
callee and 24,524 report the same blocker. The largest gains are jiff
(653), regex_automata (479) and std (398). Of the original jiff
Error and Result<(), Error> groups, 455/763 and 62/305 now lower.

The remaining 19,976 ABI failures comprise 10,727 results (4,028
Indirect, 3,500 Direct, 3,177 Pair and 22 Cast), 9,239 inputs and
10 C signatures. Of the 7,717 protection failures, 2,153 stop at
opaque NonNull byte access. Inspect typed receiver layouts next,
beginning with Vec length and slice projections. The compiler needs
to distinguish an integer field in a verified descriptor from access
through an opaque allocation pointer.

## Shared receiver reads and record arguments from 28,979 failures

The 29810a5 baseline contains 19,976 ABI failures (10,727 results,
9,239 inputs and 10 C signatures). The other 9,003 failures consist of
7,717 protection diagnostics, 698 storage failures, 275 stack failures,
191 unsupported instructions, 108 control-flow failures, seven recursive
imports, six resource limits, two unresolved imports and one missing
caller location. Every item is counted at its first stopping point.

### Shared receiver reads

The largest single body diagnostic was opaque NonNull byte access.
The receiver's forwarding ABI retained the pointer but lacked the field
layout needed to distinguish a scalar load from a protected pointer load.
Changing the ABI for all callers broke existing forwarding paths.
Commit 780a86c attaches a read-only map to eligible shared struct receivers
within the callee. It tracks the exact input through single-definition
stack copies, accounts for a hidden result pointer and requires a complete
non-overlapping field. The compiler keeps the special NonNull borrow and
compact descriptor layouts separate.

The [sharedmap test](../compiler/rs031/sharedmap.rs) reads a length at
logical offset 8 and the second pointer at logical offset 16 from its
physical cell at 48. The partial-record control rejects a four-byte read
of an eight-byte logical pointer field.

Of 2,153 original failures, 1,009 lower, 371 reach another blocker and
773 still stop on opaque access. The gains include 286 len and 107
as_slice cases. The second pass exposes 184 additional opaque access
failures, bringing the final count for that diagnostic to 957.

Grouping the 773 persistent cases by the first input gives 327 closure
environments, 225 nested references, 111 references to NonNull (101
equality comparisons) and 110 others. A captured pointer or a reference
to a pointer slot needs its own backing layout. Applying a struct's
offsets to the slot would read the wrong object.

### Record arguments

After the receiver fix the largest ABI input group still comprised
9,239 items. Of these, 2,340 had a single direct pointer argument.
RawVec mutable receivers accounted for 504 rejected inputs. The fallback
previously depended on finding a tagged result or a direct tagged input
even when the compiler had already identified a complete record layout.

The driver now composes checked record arguments with existing result
classifiers, including indirect results. Specialized transports take
priority. The [recordargs test](../compiler/rs031/recordargs.rs) passes
the same storage by mutable borrow and by value. Only the borrow updates
the caller's count. Both preserve its tagged pointer. The fallback keeps
the existing physical frame limit, excludes packed and union receivers
and leaves zero-sized slice iterator endpoints to specialized handling.

This pass adds 3,390 successes across 66 profiles. By prior diagnostic
these were 2,384 input failures, 948 Indirect results, 42 Direct results
and 16 Pair results. The result counts include cases where classification
could only finish after the arguments were accepted.

| First stopping point | Baseline | Shared reads | Record inputs |
| --- | ---: | ---: | ---: |
| Definition ABI | 15,981 | 15,981 | 8,835 |
| Callee ABI | 3,995 | 3,995 | 3,085 |
| Import | 2 | 2 | 2 |
| Body | 8,843 | 7,834 | 12,500 |
| Static | 158 | 158 | 158 |
| Total failures | 28,979 | 27,970 | 24,580 |
| Lowered | 56,869 | 57,878 | 61,268 |

Matching profile, codegen unit, index and item across all 85,848 rows
shows 4,399 new successes across 70 profiles and no regressions. Another
6,266 items changed diagnostic or callee and still fail. The other
18,314 failures are unchanged. The largest gains were regex_automata
(848), object (607), std (260), regex_syntax (237) and annotate_snippets
(212). These are lowering results, not a linked guest rustc build.

The 11,920 remaining ABI failures include 3,518 inputs, 10 C signatures
and 8,392 results (3,673 Direct, 3,427 Pair, 1,268 Indirect and 24 Cast).
Of the 11,194 protection failures, missing opaque NonNull authority
(1,917) now leads, followed by protected pointer used as integer (1,834)
and unprotected record field (1,215). Investigate argument forwarding
from checked record fields first, especially Vec mutation. An opaque
call argument requires a live tagged source and its original permissions.

The linked suite caught a layout ordering issue in clone_arc that the
survey did not exercise. The final driver resolves Arc's atomic counter
before attaching a generic field map. The final run passed 219 linked
tests, the standalone QEMU and MCPUR2 replays, 2,678 checksums and the
separate 10,715-item foundational library survey.

## From 24,580 to 22,347 failures

The baseline at 77694a7 had 11,920 signature failures and 11,194
protection failures. The other 1,466 split into storage (741), stack
(358), instruction selection (206), control flow (138), recursive
imports (14), resource limits (6), unresolved imports (2) and one call.

| First stopping point | 77694a7 | Forwarding at a7e8220 | Tagged results |
| --- | ---: | ---: | ---: |
| Definition signature | 8,835 | 8,835 | 6,891 |
| Callee signature | 3,085 | 3,085 | 2,480 |
| Unresolved import | 2 | 2 | 2 |
| Body lowering | 12,500 | 11,814 | 12,816 |
| Static | 158 | 158 | 158 |
| Total failures | 24,580 | 23,894 | 22,347 |
| Lowered | 61,268 | 61,954 | 63,501 |

The first 686 gains came from forwarding protected records. Vec mutation
can call a shared method on the same record when the layouts agree.
A closure can borrow its capture directly. A nested shared reference
needs a load from its verified pointer cell. The linked forwarding test
checks both the data pointer and the changed or preserved length.
All 73 Vec set_len cases lowered. The two remaining set_len signatures
belong to ArrayVec. The fixture uses release assertion and overflow
settings while disabling MIR inlining. Enabling debug assertions adds
an external panic_nounwind_fmt dependency to the isolated link.

The largest common signature problem was pointer transport. After
forwarding, 3,663 of 3,673 Direct failures had a pointer result and
1,518 of 3,427 Pair failures had two pointer lanes. The driver checks
physical field offsets and kinds across variants. Tuple support here
is limited to results. The driver uses the existing single-tag and
mixed conventions where possible. Two independent tags
travel in R0/R1 and R2/R3 and spill to separate protected cells.
The tagpair test swaps pointers across a nested call and reads both
allocations. Record stores accept a protected address or a proven zero.
Scalar home proofs expire at block boundaries. The expanded record
limit stays at 4,080 bytes.

This second change lowered 1,547 more items. Their previous blockers
included 594 Pair results, 477 Direct results and 476 body failures.
Comparing all 85,848 identities across 121 profiles found 2,233 new successes in 60 profiles and no losses.
Of the remaining failures, 2,606 changed diagnostic or callee. The
largest gains were regex_automata (411), object (190), jiff (151),
gimli (143) and std (133). The survey measures lowering only.

The remaining 9,371 ABI failures include 3,666 inputs, 11 C signatures
and 5,694 results (2,405 Pair, 1,966 Direct, 1,297 Indirect and 26 Cast).
Protection now accounts for 11,288 failures. The largest diagnostic,
protected pointer used as integer (2,258), spans several operations.
In a 48,043-item sample at a7e8220, 1,240 hit this diagnostic, including
558 immediate operations and 403 scalar memory accesses. Investigate
constant pointer offsets first. Keep checks for bounds, typed storage
and pointer provenance separate from integer arithmetic.

The final run passed 221 linked tests, standalone QEMU and MCPUR2
replays, 2,691 checksums and all 10,715 foundational library items.

## Protected offsets and raw arguments after e262a10

The 22,347 first failures split into protection (11,288), ABI (9,371),
storage (829), stack (451), instruction selection (223), control flow
(162), recursive imports (14), resource limits (6), unresolved imports
(2) and one caller-location failure. Of the ABI failures, 3,666 involved
inputs, 5,694 involved results and 11 involved C signatures.

Tracing the scalar load that rejected a protected pointer separated
2,258 failures into the following uses.

| First use | Items |
| --- | ---: |
| Immediate addition | 1,017 |
| Scalar memory store | 774 |
| Binary operation | 207 |
| Scalar record field store | 138 |
| Scalar call argument | 112 |
| Scalar return | 9 |
| Comparison | 1 |

The scalar fallback tried to load both operands as integers. For an
opaque base and a scalar byte displacement the emitter now reloads the
protected pair, uses PADD and spills the pair with its local origin.
An address-taken, single-definition pointer parameter spill needs a
protected cell even when its Rust size is eight bytes. Other scalar
stores still require a proven destination layout.

The larger gain comes from using checked pointer lanes for raw
aggregate arguments and for additional tuple and slice results.
The driver checks physical layout and records the first raw argument's
mutability. A thin pointer or view can then supply a protected address
without reading the pointee. Mutable raw receivers require writable
storage on that path. Wrapping methods bypass the new tagged fallback.
The linked displace case checks an eight-byte field offset, a 24-byte
stride, a one-past result and a fault past the end of a 48-byte object.

| First blocker | e262a10 | After |
| --- | ---: | ---: |
| Definition signature | 6,891 | 4,403 |
| Callee signature | 2,480 | 1,806 |
| Unresolved import | 2 | 2 |
| Body lowering | 12,816 | 13,915 |
| Static | 158 | 158 |
| Total failures | 22,347 | 20,284 |
| Lowered | 63,501 | 65,564 |

All 85,848 identities matched across 121 profiles. All 63,501 previous
successes still lowered. Of 2,063 gains across 53 profiles, 1,645 came
from ABI failures and 418 from protection failures. The largest gains
were regex_automata (401), annotate_snippets (243) and regex_syntax
(159). Another 2,978 items changed error or callee. The survey measures
isolated lowering only.

Of the original 2,258 pointer-as-integer failures, 372 now lower and
804 report a different blocker. The overall diagnostic count is 1,244
because other items now reach it. Of the 1,017 immediate additions,
255 now lower. The next blockers include aggregate argument size (215)
and opaque NonNull byte access (186). Across the whole survey, missing
opaque NonNull authority (1,470) and opaque NonNull byte access (1,268)
need separate treatment. Forwarding a tag does not prove the layout
of the pointee or grant permission to dereference it.

Verification passed 222 linked tests, QEMU and MCPUR2 replays, 2,695
checksums and all 10,715 foundational library items. Two additional
controls run separately rejected a read-only argument to a mutable raw
receiver and an adjusted pointer returned as an integer.

## From 20,284 to 18,625 failures

Starting at e50b7a7, match each profile, codegen unit, item index and
item name before comparing first diagnostics. Across 121 profiles the
same 85,848 items include 65,564 previous successes, all still lowering,
and 1,659 new successes. Another 1,099 changed diagnostic or callee.
The other 17,526 retained their first blocker.

| First blocker | e50b7a7 | Typed projections and slice arguments |
| --- | ---: | ---: |
| Protection | 12,261 | 12,001 |
| ABI | 6,209 | 4,780 |
| Storage | 830 | 838 |
| Stack | 454 | 467 |
| Instruction selection | 324 | 325 |
| Control flow | 175 | 183 |
| Recursive import | 22 | 22 |
| Resource limits | 6 | 6 |
| Unresolved import | 2 | 2 |
| Caller location | 1 | 1 |
| Total failures | 20,284 | 18,625 |
| Lowered | 65,564 | 67,223 |

### What the two NonNull diagnostics mean

At the call boundary, 1,470 opaque arguments lacked an accepted
source. Tracing the argument homes found 511 mutable records, 260
slices, 208 local addresses, 161 buffers, 147 thin pointers, 92 scalar
homes, 62 input records and 29 others. The message covers ordinary
Rust argument transport as well as NonNull. For example, Vec::push_mut
borrows the embedded RawVec for capacity. Its pointer tag sits at byte
32 in Vec but at byte 16 in a standalone RawVec. Passing the original
address would put the length where the callee expects a tag.

In-place forwarding requires an exact field window and matching
relative tag offsets. For the pinned RawVec::capacity query, the
existing record staging code can instead copy the verified descriptor
into a temporary and rebase its tag. The query returns a number.
A by-value NonNull, Unique or enum with a verified leading pointer
lane can take an existing protected address directly.

Of 1,268 rejected opaque loads, 1,133 requested 64 bits. A word width
alone cannot distinguish a scalar from a protected field. The driver
now supplies read layouts for additional receiver types. The emitter
combines a nonnegative constant displacement with the load offset,
then checks the exact field and loads from the original base. The
sharedmap fixture reads a scalar at byte 8 and the second pointer at
physical byte 48 for logical byte 16. Partial pointer reads remain
rejected on this path.

| Original diagnostic | Lowered | Changed blocker | Unchanged |
| --- | ---: | ---: | ---: |
| Missing opaque NonNull authority | 196 | 323 | 951 |
| Opaque NonNull byte access | 215 | 98 | 955 |

Other items now reach these checks, leaving 1,161 authority failures
and 982 load failures across the whole survey.

### Largest gain

Of 1,659 gains, 935 previously failed ABI classification and 724
failed protection checks. Aggregate slices already had a result
convention. For nonzero-sized elements the matching input convention
transports the protected
data pair and element count separately. The fallback rejects a
mutable pointer or reference result when a shared aggregate slice
could supply it. A verified Vec::as_mut_ptr call retains the exclusive
receiver's write permission. A raw cast alone cannot grant it.

The gains cover 47 profiles, led by regex_automata (359),
annotate_snippets (187), object (168), regex_syntax (153) and gimli
(145). Method names include index_mut (215), index (174),
as_mut_slice (128) and push_mut (85). The survey measures isolated
lowering. The linked tests separately check the scalar value, pointer
identity, element count, capacity and unchanged vector fields.

### Other first blockers at e50b7a7

Tracing the rejecting operations in the baseline separates two large
groups that otherwise look like the same representation problem.

* Of 1,244 protected pointers used as integers, 768 reached scalar
  memory stores and 146 reached scalar record stores. Another 121
  reached scalar arguments, 80 binary operations, 71 immediate
  operations, 33 comparisons, 24 scalar returns and one pointer
  displacement. A store needs evidence for the destination tag cell.
* Of 1,177 incompatible record arguments, 911 had no parent layout
  at the projection site. Of those, 779 were opaque addresses. The
  remaining 266 had a parent but incompatible projected fields.
  Recovering the former requires tracing the input or call that
  established the layout. Relaxing field equality would not help.
* Of 581 thin pointer return failures, 541 came from the tagged result
  path. Of 689 aggregate argument size failures, 403 had an opaque
  source. That diagnostic also checks representation and permissions.

AnkaCC at 27a94b0 checks the member width against the remaining
parent extent in qsgmember and narrows the runtime view through
qsgview. Rust uses the same bounds rule in Layout::part. A contiguous
C member view cannot by itself remap the Rust pointer cells stored
after a record. The Rust lowering uses Records::transfer for that case.

Verification passed 222 linked tests, 111 scalar and slice rejection
controls, standalone QEMU and MCPUR2 replays, 2,703 checksums and all
10,715 foundational library items.

## Protected record storage and layout recovery (baseline baf07ae)

All 85,848 item identities matched across 121 guest profiles by profile,
codegen unit, index and symbol. All 67,223 prior successes still lower.
Of 18,625 failures, 1,244 now lower, 1,448 report a different first
diagnostic or callee and 15,933 remain unchanged. These are isolated
lowering results. A changed diagnostic still counts as a failure.

| First blocker | Before | After | Newly lowered from this group |
| --- | ---: | ---: | ---: |
| Protection | 12,001 | 11,858 | 570 |
| ABI | 4,780 | 3,506 | 674 |
| Storage | 838 | 866 | 0 |
| Stack | 467 | 483 | 0 |
| Instruction selection | 325 | 421 | 0 |
| Control flow | 183 | 216 | 0 |
| Recursive import | 22 | 22 | 0 |
| Resource limits | 6 | 6 | 0 |
| Unresolved import | 2 | 2 | 0 |
| Caller location | 1 | 1 | 0 |
| Total failures | 18,625 | 17,381 | 1,244 |
| Lowered | 67,223 | 68,467 | |

### Where protected values lost their layout

Tracing the rejecting operations at baf07ae localized 1,294 protected
pointer uses as integers. Of these, 779 reached scalar memory stores,
146 reached scalar record fields, 125 reached scalar call arguments,
104 reached immediate operations, 82 reached binary operations, 33
reached comparisons, 24 reached scalar returns and one supplied a
pointer displacement.

| Scalar store destination | Before | Lowered | Changed blocker | Unchanged |
| --- | ---: | ---: | ---: | ---: |
| 8-byte stack slot | 473 | 34 | 297 | 142 |
| 16-byte stack slot | 285 | 219 | 60 | 6 |
| Indirect store | 21 | 0 | 0 | 21 |

A one-word spill could come from a tagged call result or a verified
field load. A two-word spill could hold a pointer and an integer or two
pointers. The scalar cell path lost that distinction. The compiler now
traces unique sources and allocates a separate tag cell for each proven
pointer. The field writer still rejects an integer in a protected field.
Two-word spills had the highest success rate, including 76 new_edge and
52 new_kv definitions across the survey. Of the one-word cases, 124
now stop at a thin pointer mismatch, including Box operations borrowing
a ManuallyDrop wrapper. A tag on the stored value alone cannot describe
a borrow of the wrapper.

Of 1,226 incompatible record arguments, 940 lacked a parent layout,
including 808 opaque addresses. The other 286 failed field equality.
The compiler retains a read-only view of a checked receiver through
bounded constant offsets. It stages a child record when its tag offsets
differ. This cleared 110 missing-parent cases and exposed another
blocker in 139, including 78 unsupported loads. All 286 field mismatches
still fail. Of 794 unprotected record field failures, 409 had a scalar
source. All 794 still fail.

### Which changes helped most

The baseline ABI failures comprised 3,251 definitions and 1,529 calls.
The existing checked record conventions now cover tuples and closure
environments after specialized transports have had priority. For example,
selecting the general tuple layout too early broke a jiff return containing
a borrowed string. Replaying that item confirmed that the specialized
layout must take precedence.

| Rejected ABI component | Before | Newly lowered |
| --- | ---: | ---: |
| Inputs | 2,033 | 344 |
| Indirect result | 1,140 | 227 |
| Direct result | 647 | 93 |
| Pair result | 923 | 10 |
| Cast or C convention | 37 | 0 |

Alongside the 253 store and 110 projection gains, protection gains
include 140 exact receiver returns, 43 opaque loads, 16 aggregate
arguments and eight opaque authority checks. The gains span 46
profiles, led by regex_automata (233), std (81), object (77),
ar_archive_writer (75) and wasm_encoder (73).

Other baseline blockers include 315 non-memory constants, 300 missing
fixed immutable allocations and 96 unsupported relocations. The stack
failures concern tracking stored values. Unsupported loads (189) and
stores (132) dominate instruction selection. All 183 control-flow
failures lack a compatible block argument home. Six frames exceed the
local limit. Newly reached checks explain why some totals increased.
The largest remaining protection diagnostics are missing opaque
authority (1,301) and incompatible record arguments (1,182).

### Linked checks and AnkaCC comparison

At Anka revision 27a94b0, q61 and q62 in ankacc2_stage3.c select
protected stores and loads by type. qsgmember checks the remaining
extent before narrowing a view. The same rules apply here. Rust's
out-of-line tag cells also require remapping. For an Envelope holding a
Token followed by a State, the second tag is at byte 48 in Envelope
and byte 16 in State. Adding the logical displacement of eight to the
parent address would look at byte 24. The linked projected case
reproduced a fault with that approach and reads 73 after staging with
Records::transfer. The same test checks a stack spill, tuple transport,
two shared reference cells and the caller-visible builder update.

## Opaque authority and record arguments (baseline 8e24c6a)

Replaying the same 85,848 items across 121 profiles raised isolated
lowering successes from 68,467 to 69,296. All previous successes stayed
green. Of 17,381 failures, 829 now lower, 278 hit a different blocker
and 16,274 retain their first diagnostic and callee. That leaves 16,552
failures. This measures individual items, without requiring a linked
guest build.

| First failure | Before | After |
| --- | ---: | ---: |
| Protection | 11,858 | 10,998 |
| ABI | 3,506 | 3,506 |
| Storage | 866 | 866 |
| Stack | 483 | 503 |
| Instructions | 421 | 430 |
| Control flow | 216 | 216 |
| Recursive imports | 22 | 22 |
| Frame limit | 6 | 8 |
| Unresolved imports | 2 | 2 |
| Call | 1 | 1 |

ABI rejections split between 2,250 definitions and 1,256 call targets.
Inputs account for 1,447. The rest involve pair (919), indirect (628),
direct (475), cast (26) and C convention (11) cases. Storage includes
336 non-memory constants, 304 missing fixed allocations and 98 unsupported
relocations. Stack tracking loses stored values. Loads and stores account
for 417 of 421 instruction failures. All 216 control-flow failures need a
compatible block argument home.

### Tracing protection failures

| Original check | Before | Newly lowered | Different blocker |
| --- | ---: | ---: | ---: |
| Missing opaque NonNull authority | 1,301 | 417 | 166 |
| Record argument without parent layout | 799 | 233 | 54 |
| Record argument with incompatible fields | 383 | 36 | 38 |
| Opaque NonNull byte access | 957 | 143 | 0 |

The opaque argument check covered several kinds of input, including
340 mutable records, 296 buffers, 226 thin pointers and 198 locals.
A direct closure capturing just a shared reference to a string reference
lost the descriptor type at entry. Keeping the descriptor restores the
data tag, extent and count through calls such as map_err. Core's
NonNull::as_ptr can forward the existing tag without granting byte access.

Of 799 missing layouts, 667 came from opaque pointers and 105 from thin
pointers. Rust reference fields and shared reference results now supply
the referent layout. Updating a referenced record requires both an
exclusive parent and a mutable reference field. Projecting a shared child
from mutable storage also requires moving its tags to the child's offsets.

Of 383 field mismatches, 242 came from mutable storage. A reader with a
byte slice and a position uses an opaque tag and count on mutable entry.
A shared method expects a byte span too. Keep the original ABI and stage
a shared descriptor only for a matching layout. Validate the count with
PADD before constructing the span. A broader change to mutable argument
layouts broke 15 previously passing items and was discarded.

Gains span 44 profiles, led by object (146), ar_archive_writer (137)
and regex_automata (132). The largest remaining protection checks are
incompatible record arguments (845), unprotected record fields (831),
opaque byte access (820) and aggregate argument size (765).

### Linked checks and reuse

Anka 27a94b0 uses q61/q62 for typed pointer-cell transport and qsgmember
for checked member access in ankacc2_stage3.c. The external pointer
case in userspace_rebuild/structures_tests.rs informed the linked
projection check. The Rust path reuses Records::transfer and check_span
to handle separate tag offsets and slice metadata. The linked reader
returns 12 for count 3 and position 9, advances to 10, and faults for
count 17 on 16 bytes. The nested mutable reference returns the old
value 37 and stores 95 in the original State. The rejection control
exercises an attempted write through a shared Holder.

## Record arguments and protected fields (baseline abfaf2c)

The same 121 profiles and 85,848 item identities yielded 70,069 lowering
successes, up from 69,296. All prior successes still lower. Of 16,552
failures, 773 now lower, 351 reached a different diagnostic or callee,
and 15,428 retain the original blocker. This leaves 15,779 isolated
failures. A caller can lower while one of its callees still fails.

| First failure | Before | After |
| --- | ---: | ---: |
| Protection | 10,998 | 10,186 |
| ABI | 3,506 | 3,506 |
| Storage | 866 | 866 |
| Stack | 503 | 529 |
| Instructions | 430 | 440 |
| Control flow | 216 | 219 |
| Recursive imports | 22 | 22 |
| Frame limit | 8 | 8 |
| Unresolved imports | 2 | 2 |
| Caller location | 1 | 1 |

The ABI failures comprise 2,250 definitions and 1,256 call targets.
The rejected components were inputs (1,447), pair (919), indirect (628),
direct (475), cast (26) and C convention (11). Storage includes 336
non-memory constants, 304 missing fixed allocations and 98 unsupported
relocations. Stack failures reflect lost stored values. Unsupported loads
(269) and stores (157) dominate instruction failures. All 216 original
control-flow failures lack a compatible block argument home.

### What the record traces showed

| Original check | Before | Newly lowered | Different blocker |
| --- | ---: | ---: | ---: |
| Missing parent layout | 469 | 72 | 33 |
| Incompatible fields | 376 | 34 | 8 |
| Unprotected record field | 831 | 146 | 81 |
| Aggregate argument size | 765 | 328 | 119 |
| Scalar borrow of protected record | 292 | 114 | 12 |
| Opaque NonNull byte access | 820 | 79 | 93 |

Of the 845 incompatible arguments, 469 lacked backing layout information.
The other 376 had a layout whose fields differed from the callee's.
Compact pointer arguments lost their Rust referent type and shared
descriptors sometimes lacked a checked span. Retain read-only layouts
for the direct prefix of Rust arguments, stopping before a split or
ignored argument can change the indices. Preserve specialized encodings
such as Location. Reuse the checked byte descriptor conversion for
shared receivers.

Of 831 rejected field stores, 701 targeted an opaque pointer field.
412 attempted to store a scalar there. In 343 cases the layout also
lists an integer at the same offset and width. A union of variant
layouts cannot tell us which arm is active. These writes still need
proof of the active arm. The new stores transport existing tags or
materialize a shared literal with its byte extent. Local cells and
buffers can only supply addresses to a local buffer.

The biggest gain came from recognizing that a protected record can
contain a plain range of integers. The previous check often rejected
the entire parent. For a shared borrow, Layout::part and Layout::plain
now require complete contiguous integer fields in the requested window,
excluding padding, overlaps and tags. This clears 442 aggregate and
scalar borrow failures. Another 79 loads use the exact field layout
behind a retained reference. Gains span 43 profiles, led by object (207),
regex_automata (119) and aho_corasick (50).

### Linked checks and Anka reuse

At Anka 27a94b0, ankacc2_stage3.c uses q61/q62 for typed pointer cells
and qsgmember/qsgview to narrow a member using service 33. Rust checks
the field window in the compiler and passes the offset pointer with
the callee's declared extent. The checks reject borrowing two words
starting at a pointer or spanning padding. The valid pair returns
19 + 34 even with a trailing 71. The saved reference test follows the
returned tag and then the original State tag to read 73, following the
external pointer case in userspace_rebuild/structures_tests.rs.

The literal case uses the existing SYS_LITERAL path (service 29,
core/strings.rs, commit_literal_reference) and Records::write_literal.
For a four-byte literal and position two, the linked reader returns six.

## Pointer spills, arguments and nullable returns (baseline cb631f1)

Of 15,779 failures across 121 profiles, 628 now lower, 259 hit a
different first diagnostic or callee and 14,892 retain the original
blocker. All 70,069 prior successes still lower. That gives 70,697
successes and 15,151 failures across the same 85,848 item identities.
This measures isolated lowering. A callee may still fail separately.

| First failure | Before | After |
| --- | ---: | ---: |
| Protection | 10,186 | 9,522 |
| ABI | 3,506 | 3,506 |
| Storage | 866 | 866 |
| Stack | 529 | 559 |
| Instructions | 440 | 443 |
| Control flow | 219 | 222 |
| Recursive imports | 22 | 22 |
| Frame limit | 8 | 8 |
| Unresolved imports | 2 | 2 |
| Caller location | 1 | 1 |

The ABI group spans 2,250 definition and 1,256 call failures. The
common fix across the largest protection groups was to retain Rust
pointer types when CLIF uses an integer-sized lane for a pointer.

| Original protection diagnostic | Original | Newly lowered | Different blocker | Same blocker |
| --- | ---: | ---: | ---: | ---: |
| Protected pointer used as integer | 745 | 121 | 82 | 542 |
| Missing opaque NonNull authority | 735 | 234 | 123 | 378 |
| Unprotected thin pointer return | 633 | 255 | 38 | 340 |
| Invalid mixed reference return | 68 | 18 | 16 | 34 |

### Where the pointer information went missing

* Of 745 integer uses, 180 were scalar stores, 164 record stores,
  137 scalar arguments, 120 immediate adds, 85 binary operands,
  34 comparisons, 24 returns and one displacement. A trusted load
  of a complete pointer field now reserves a tag cell for the spill
  (68 gains). Constant byte offsets on thin pointers use PADD and
  discard the old extent (53 gains). Masking and remainder still
  require a separate contract for observing a pointer as an integer.
* The 735 opaque arguments included 216 buffers, 129 scalars, 121
  mutable records, 101 thin pointers, 61 locals and 45 shared inputs.
  A callee can expect a pointer value, a reference to its tag cell or
  a record borrow. Check the argument position, exact layout and
  write permission. A proven zero can fill a raw pointer or the
  zero niche of a pointer at offset zero. Arbitrary integers fail.
* Of 633 thin return failures, 589 involved tagged returns. Different
  branches can write a real pointer and a null to the same logical
  slot. Track exact eight-byte zeros in the current block, invalidate
  on overlapping stores and retain the evidence on a reloaded scalar.
  This recovers 150 scalar returns. Other paths forward an existing
  protected address, including a matching borrowed record. An erased closure
  return cannot establish permission to turn a shared reference into
  a writable capture. The unoptimized FnMut rejection checks this.

Gains span 48 profiles, led by regex_automata (132), annotate_snippets
(58) and std (52). Of the 259 changed blockers, 57 now require writable
raw storage and 44 reach a protected record field check.

### Linked checks and Anka reuse

At Anka 27a94b0, ankacc2_stage3.c q61 and q62 select pointer stores
and loads (41 and 40) for typed cells. The Rust spill uses the same
16-byte cell contract as src/anka64/core.rs pointer_store and
pointer_load. The linked spilled_count case follows the stored
reference and reads 37. get_next passes a record in the second position
and returns 38. qsgscale checks element scaling before PADD (39).
CLIF IaddImm already supplies bytes.

The scalar-zero rejection in core/tests/unions.rs is a useful boundary
case. Rust adds type information for Option that the C union lacks.
null_argument passes None and returns 42. maybe_state checks both
the null pair and a dereference through Some. A transmuted runtime
integer passed to the same Option<NonNull<State>> parameter is rejected.

## Record calls and enum construction (baseline 9793026)

The same 85,848 item identities in 121 profiles yielded 71,075 lowering
successes, including all 70,697 prior successes. Of 15,151 failures,
378 now lower, 87 reach another diagnostic or callee and 14,686 retain
the same first blocker. The remaining 14,773 are isolated lowering
failures. A successful caller can have a failing dependency.

| First blocker | Before | After |
| --- | ---: | ---: |
| Protection | 9,522 | 9,121 |
| ABI | 3,506 | 3,506 |
| Storage | 866 | 866 |
| Stack | 559 | 571 |
| Instructions | 443 | 453 |
| Control flow | 222 | 223 |
| Recursive imports | 22 | 22 |
| Frame limit | 8 | 8 |
| Unresolved imports | 2 | 2 |
| Caller location | 1 | 1 |

Aggregate fields (3,454) and reference transport (1,895) were the
largest protection groups. ABI failures split into 2,250 definitions
and 1,256 direct calls. The other main causes were non-memory constants
(336), fixed immutable storage requirements (304), unknown stack values
(534), unsupported loads and stores (439) and block argument mismatches
(222).

| Original diagnostic | Before | Lowered | Different blocker | Unchanged |
| --- | ---: | ---: | ---: | ---: |
| Incompatible record argument | 744 | 98 | 26 | 620 |
| Unprotected record field | 653 | 182 | 41 | 430 |
| Partial protected field | 256 | 67 | 0 | 189 |
| Iterator pair requires writable storage | 64 | 31 | 14 | 19 |

### Where the field layout matters

Of the 744 calls, 398 lacked a parent layout. Preserve the layout and
permission of actual Rust reference inputs and returned borrows, including
constant offsets within a record. This recovered 63 calls. The other 346
had conflicting fields. Of these, 148 expected a raw slice descriptor.
A shared callee can require a separate byte span where the parent only
stores a pointer and a count. Use the source type to identify byte
members and captured references, verify matching offsets and tag cells,
and check the byte count against the protected root when materializing
a descriptor. Recovery of compatible fields cleared another 35 calls.

Of the 653 rejected field stores, 540 targeted opaque pointer fields.
In 357 cases a scalar had an integer field of the same width at the same
offset in the combined layout. For 164 of these, the compiler can now
prove which enum variant owns that word. It also recovers 67 narrower
stores. Use rustc's discriminant offset, width and encoding and a unique
matching store in the same block. For a null pointer niche, check the
stored pair before using an integer field of the non-null arm. Clear
inactive tags at their full-layout offsets. Whole-record copies keep
the combined layout. The other 18 field gains forward protected addresses
or nullable views.

The 378 gains span 37 profiles, led by regex_automata (75), object (73)
and jiff (45). Another 24 items now stop at a record argument, leaving
644 such failures. Opaque NonNull byte access now leads protection with
655. In the original 653 cases, 318 were trusted 64-bit loads at offset
zero with no defining instruction recovered for the address. These need
type evidence to distinguish compact pointer cells from record contents.

### Linked checks and Anka reuse

At Anka 27a94b0, ankacc2_stage3.c qsgmember and qsgview use service 33
to narrow a field. The Rust path checks the source window and uses the
existing tagged copy and checked span operations. byte_count returns
the logical length 3 from a backing span of 16. update_returned sees 99
and writes 95 through the original reference.

The stale-tag checks follow the coverage in core/tests/unions.rs.
AnkaCC has no equivalent of rustc's enum niche table. The linked Packet
test seeds both tag cells, then selects either Number(41), clearing both,
or Link, retaining the pointer to 73. The Result test reads a length of
3 at an offset also used for a pointer by the other arm. The former
mixed-variant rejection is covered as a positive branch test. Constructing
the pointer arm from an arbitrary integer remains a rejection control.

## Compact pointer cells and nested byte slices (baseline fc16ba1)

Across 121 profiles, 71,365 of 85,848 items now lower, including all
71,075 prior successes. Of the 14,773 original failures, 290 lower, 45
reach a different blocker and 14,438 retain the same first blocker.
These are isolated results. A lowered caller can still depend on a
failing callee.

| First blocker | Before | After |
| --- | ---: | ---: |
| Protection | 9,121 | 8,831 |
| ABI | 3,506 | 3,506 |
| Storage | 866 | 866 |
| Stack | 571 | 571 |
| Instructions | 453 | 453 |
| Control flow | 223 | 223 |
| Import | 22 | 22 |
| Resource | 8 | 8 |
| Unresolved import | 2 | 2 |
| Call | 1 | 1 |
| Total | 14,773 | 14,483 |

### Where type information was lost

The 655 opaque NonNull byte accesses included 373 addresses traced to
entry arguments. Another 93 came from loads, 89 from calls and 89 from
address arithmetic. Eleven had no identified source. The old entry logic
recognized only an initial run of shared reference cells. A trusted load
through a shared NonNull cell could therefore look like an arbitrary
read of an opaque object.

Use the same thin-cell test on both sides of a call. Record individual
direct argument positions, stop before a split and require a trusted
64-bit load at offset zero. Recover reference layouts for a two-word
closure passed as a pair from the physical capture offsets. Of the 655
cases, 210 now lower, including 111 equality methods. Another 34 reach
later blockers and 411 still fail on opaque access.

Of 644 incompatible record arguments, 334 lacked a parent layout and
310 had conflicting field maps. A nested shared byte slice can occupy
a pointer and count in its parent while the callee expects a separate
checked span. Track shared byte members by argument and logical offset
through unpacked structs, tuples and closures. Rebase a fully initialized
incoming byte iterator when a callee needs its remaining range. These
changes and the recovered reference layouts clear 31 field conflicts
and two missing layouts. Eleven other record calls advance and eleven
former opaque loads now stop here, leaving 611. The 94 missing layouts
from Iadd merit separate work. A Rust element stride alone does not
establish the protected field locations.

The other 47 gains came from pointer use as an integer (29), unrelated
pointer comparison (8), missing opaque authority (6) and aggregate size
(4). Gains span 37 profiles, led by jiff (61), regex_automata (29)
and annotate_snippets (27).

### Linked checks and Anka reuse

At Anka 27a94b0, ankacc2_stage3.c q61 and q62 transport tagged cells.
qsgmember and qsgview narrow a member with service 33. The Rust path
uses existing tagged loads and stores and checks the logical length
against the backing span. The linked nested_reader case reads a slice
at offset 8 with its tag at 32. Length 3 and position 9 give 12.
Length 17 over a 16-byte span traps.

Pointer equality and low-bit alignment masks reuse the private RS03
address query (0x4144). The bridge uses Anka's syscall_read_span with
length zero to authenticate a backing object and offset. The linked
checks cover separate cells holding aliases, distinct objects, two
nulls and null versus non-null. Ordering unrelated pointers remains
unsupported. Missing acknowledgement faults. As described in RS03.1,
native Anka, standalone QEMU and MCPUR2 still need an agreed service
for these address queries.

## Protected moves, destructors and Rust ABI coverage (baseline c798e6c)

Of 85,848 items across 121 profiles, 71,608 now lower, including all
71,365 earlier successes. Among the original 14,483 failures, 243 now
lower, 532 reach a different diagnostic or callee and 13,708 retain the
same first blocker. This survey checks isolated lowering. Dependencies
and runtime services can still prevent a program from running.

| First blocker | Before | After |
| --- | ---: | ---: |
| Protection | 8,831 | 8,947 |
| Definition ABI | 2,250 | 2,038 |
| Call ABI | 1,256 | 1,054 |
| Storage | 866 | 866 |
| Stack | 571 | 617 |
| Instructions | 453 | 458 |
| Control flow | 223 | 227 |
| Import | 22 | 22 |
| Resource | 8 | 8 |
| Unresolved import | 2 | 2 |
| Call | 1 | 1 |
| Total | 14,483 | 14,240 |

### Spills, copies and calls

Of 527 pointer-as-integer failures, 172 occurred in record stores.
The destination lacked a layout in 97 cases. The other 75 reached
a scalar field of a known record. Trace direct stack stores and stores
through stack addresses back to typed definitions. Reserve tag cells
for complete, unambiguous word sequences. For two-arm enums with an
integer discriminant or integer niche, rustc can identify an integer
that overlaps a pointer in the other arm. Snapshot the discriminant
and logical word together and guard scalar use against the selected
arm. A pointer use reads its own tagged cell. The linked MixedWord
case places a stale tag next to the numeric payload 31 and checks
that adding 11 yields 42. The pointer arm observes a live pointer.

Another 194 failures occurred at scalar call arguments. In 100 cases
rustc needed the offending address for the misalignment panic lang
item. Query it before staging the arguments, using the existing
private RS03 address service and its acknowledgement check. That
service still requires a native runtime contract. The other sites
were scalar stores (74), binary operations (27), returns (24),
immediate operations (23), comparisons (10) and three other uses.
Of the 527, 53 now lower (30 record stores, 20 calls and three scalar
stores), 157 advance and 317 retain the diagnostic.

### Array and slice projections

Of 611 rejected record arguments, 322 lacked a parent layout and 289
had incompatible field maps. All 76 dynamically indexed slice drop
cases now lower. Match rustc's slice glue to its element destructor,
check count times physical stride against the backing span before the
first call, and verify the logical displacement and index. Fixed arrays
have a common tag table. Scale the payload and tag offsets separately
and commit the projected element through the original index.

At Anka 27a94b0, ankacc2_stage3.c qsgscale checks scaling by dividing
back and qsgview narrows the resulting member. Rust additionally has
to account for separate tag storage. Two 16-byte guards occupy 64
physical bytes. The second payload starts at 16 in the fixed array and
at 32 in the slice. Linked tests observe 7 then 19 in both cases.
Counts of three and usize::MAX trap before either destructor runs.

A projected record may also omit a redundant narrower integer at an
identical offset when it preserves every pointer and every required
field. Two conflicting maps now lower and 22 reach stack diagnostics.
Other failures moving into this category bring the remaining total
to 568.

### Definition ABI work

The 2,250 rejected definitions comprised 1,288 result layouts, 952
input layouts and 10 C ABI cases. The Rust fallback now recognizes
MaybeUninit through its lang item, checks pointer lanes against the
actual field map, and handles borrowed arrays of MaybeUninit and
tuple references. The linked wrap_tag case returns a protected
pointer through MaybeUninit and reads the original byte 73.

Of those definitions, 100 now lower and 112 advance, including 62
that still need a compatible thin pointer. Twelve former call ABI
failures also lower. Thin pointer failures overall increased from
487 to 702 as more bodies reached lowering. The 2,038 remaining
definition failures still include mixed pointer/integer result
representations that require a discriminant-aware calling convention.

## Thin record borrows and mixed results (baseline e536a83)

The same 121 profiles contain 85,848 items. All 71,608 previous
successes still lower. Of 14,240 failures, 219 now lower across 30
profiles, 318 reach a different blocker and 13,703 retain the original
diagnostic and callee. That leaves 14,021 failures in isolated lowering.

| First blocker | Before | After |
| --- | ---: | ---: |
| Protection | 8,947 | 8,721 |
| Definition ABI | 2,038 | 2,038 |
| Call ABI | 1,054 | 1,054 |
| Storage | 866 | 866 |
| Stack | 617 | 624 |
| Instructions | 458 | 458 |
| Control flow | 227 | 227 |
| Import | 22 | 22 |
| Resource | 8 | 8 |
| Unresolved import | 2 | 2 |
| Call | 1 | 1 |

### Thin pointer compatibility

Of 702 incompatible thin pointers, 618 were zero-width arguments
backed by mutable records (301), buffers (284) or shared records (33).
The transport signature erased the borrow. Recover its field map and
mutability from a single direct Rust reference. Check the source span,
fields and physical tag offsets before forwarding the protected pair.
A shared source cannot satisfy an exclusive borrow.

A returned thin reference can load a complete, unambiguous field only
when the verified argument and returned borrow agree on the layout.
This reuses the record projection and read paths. At Anka 27a94b0,
ankacc2_stage3.c q61 and q62 likewise distinguish protected cells from
ordinary words. Rust needs the monomorphized field map to locate each
tag. The linked manual_token case follows the spilled token to byte
73. The manual_count case reads 37 through a mutable borrow.

Thin pointer failures fell to 165. The 219 successes include 105
into_raw_with_allocator instances. Of the 318 later failures, 154 lack
opaque NonNull authority and 67 fail mutable aggregate reborrowing.
In particular, 75 as_leaf_mut calls now reach the former check and 66
reach the latter. These are candidates for tracing the returned
node borrow into the next projection.

### Definition ABI breakdown

The 2,038 unsupported definitions comprise 902 input failures, 10 C
ABI failures and 1,126 result failures. Of the results, 564 use pair
passing, 354 indirect, 188 direct and 20 cast. The field trace found
443 result layouts with an integer and a protected pointer at the
same logical offset, including 369 pairs and 74 indirect results.

Of 429 pairs with an I64 followed by a pointer, 369 have that overlap.
For example, Result<usize, io::Error> can carry a number or a protected
pointer at offset eight. A fixed pointer lane would lose the numeric
arm. Supporting this requires callers and callees to agree on how the
discriminant selects the active payload and to ignore stale tags in
the other arm. The thin borrow change leaves these ABIs rejected.

### Shared provenance, record layout and mixed Result transport

On the same 85,848 isolated items across 121 profiles, the 14,021
failures at 2e632f8 fell to 13,857 after the storage changes and to
13,317 after the ABI changes. All 71,827 previous successes remained
successful. The 704 new successes span 46 profiles. A further 673
items changed blocker and 12,644 retained their original blocker.
These are lowering results. They do not measure complete guest builds.

* A shared provenance table tracks backing storage, readable extent,
  incoming borrows and local storage across projections and calls.
  Record classification and physical layout use the same checked tag
  offsets. A projected byte slice needs a verified length field and
  must fit within its backing view.
* Import and definition classification now cover more typed record
  arguments, including contiguous integer fields without padding.
  Single mutable raw cells and special iterator endpoints retain
  their existing restrictions.
* For direct-tag Rust Result pairs with a 64-bit unsigned integer
  and an opaque pointer sharing offset eight, the tag selects the
  payload. The protected pair and integer use separate storage.
  Returns use R0:R1 for the pair, R2 for the tag and R3 for the
  integer. Arguments carry the tag, aligned pair and integer, even
  when the packet boundary splits them. The inactive value is cleared.
  Scalar zero can denote a null pair. Nonzero integers cannot supply
  pointer authority. This convention does not cover arbitrary enums,
  niche encodings or indirect overlapping payloads.

Of 2,038 unsupported definitions, 438 now lower, 270 reach another
blocker and 1,330 remain unsupported. Of the 369 overlapping result
pairs identified above, 215 now lower, 109 changed blocker and 45
remain unchanged. Call ABI failures fell from 1,054 to 744. Protection
failures rose from 8,721 to 8,947 as more items reached those checks.

### Pointer authority at joins, copies and returns

The 85,848-item survey at 7c33438 had 13,317 failures. With the same
121 profiles, 536 newly lower across 37 profiles, leaving 12,781.
All 72,531 previous successes still lower. Another 365 failures changed
blocker and 12,416 retained their first blocker.

| Previous diagnostic | Newly lowered |
| --- | ---: |
| Unknown stack value | 157 |
| Missing protected NonNull value | 117 |
| Invalid block argument home | 95 |
| Missing protected copy destination or source | 95 |
| Invalid protected array reference return | 35 |
| Invalid nullable slice view | 19 |
| Unprotected thin pointer return | 18 |

The emitter copies opaque tags in parallel on control-flow edges.
A multiply-written pointer spill has a separate tag cell and each reload
takes a snapshot. A join inherits a record view only when every input
proves the same complete layout. Permissions are intersected. Unknown
back edges cannot supply extra authority. Shared literal arms carry
their own bounds and the absent arm returns a cleared pair.

Whole-slot memcpy planning follows verified field layouts in both
directions. The logical bytes and tag cells are transferred separately.
A 40-byte borrowed Message exercises an actual memcpy into a fresh
temporary, with the first pointer tag at physical offset 48.
An opaque NonNull identity call carries an empty byte window and
preserves the caller's protected value. A mutable slice can return a
fixed array view only with its original incoming root and bound checked.

Protection failures fell from 8,947 to 8,691, stack failures from
652 to 473, and control-flow failures from 252 to 151. The 365
changed blockers include 80 invalid raw casts, 56 attempts to copy into
a read-only input and 51 conflicting protected copy layouts. The 592
missing opaque NonNull authority failures are a separate diagnostic
from the missing protected NonNull values above.

### Follow-up after the lowering failures are resolved

Use the [rustc development guide to compiletest](https://rustc-dev-guide.rust-lang.org/tests/compiletest.html)
to plan end-to-end tests with real Rust source. Compile and link complete
programs with the Anka64 backend, then run them on the target. Start
with branch-selected references, aggregate copies, returned borrows
and mixed Result payloads. Check output and exit status against the
expected behavior and keep runtime results separate from the lowering
survey. Include cases that must fail compilation or trap at runtime.

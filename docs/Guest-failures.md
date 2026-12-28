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

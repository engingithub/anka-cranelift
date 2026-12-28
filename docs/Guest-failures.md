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

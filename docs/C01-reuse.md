# C01 — Reusing Anka contracts

This small test was run from a temporary directory one level below the project root with Kleis 1.0.0. All three examples passed. Save the block as `theories/reuse.kleis` to replay it with `KLEIS_ROOT="$PWD/../kleis" kleis test theories/reuse.kleis` from anka-cranelift using the sibling checkout layout.

```kleis
import "../../anka/theories/anka107_pointer_frames.kleis"

// C01 reserves R10:R11 for addressing. Only R6 and R8 may start allocated pairs.
define c01_allocatable(p : BitVec64) =
    kind107_pair(p) ∧ ((p=bvconst(6,64)) ∨ (p=bvconst(8,64)))

example "C01 pair policy and scratch exclusion" {
    assert(c01_allocatable(bvconst(6,64)))
    assert(c01_allocatable(bvconst(8,64)))
    assert(kind107_pair(bvconst(10,64)))
    assert(¬c01_allocatable(bvconst(10,64)))
}

example "C01 committed write to R9 clears the R8 pair tag" {
    assert(machine107_raw_reg_tag(bvconst(3,8),bvconst(9,64),
        bvconst(8,64),bvconst(1,8)) = bvconst(0,8))
}

example "C01 spill fits but cannot outlive its frame" {
    let live = frame107_alive(bvconst(1,8),bvconst(7,64),bvconst(7,64),bvconst(1,8))
    assert(frame107_local(bvconst(16,64),bvconst(16,64),bvconst(32,64),bvconst(16,64)))
    assert(kind107_spill(bvconst(32768,64),bvconst(32,64),bvconst(16,64),
        bvconst(7,64),bvconst(7,64),bvconst(1,64),bvconst(1,64),bvconst(1,8)))
    assert(¬kind107_spill(bvconst(32768,64),bvconst(32,64),bvconst(16,64),
        bvconst(7,64),bvconst(7,64),bvconst(1,64),bvconst(1,64),live))
}
```

The final example passes an allocation lifetime flag from frame retirement into the spill contract. It checks that retirement alone changes eligibility while address, scope and generation inputs stay fixed. The complete spill and reload sequence remains a separate [C01 obligation](C01-prototype.md).

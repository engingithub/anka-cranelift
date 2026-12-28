# Native guest drop glue

At 3ade4ed the 121-profile dependency replay had 1,923 rejected
`drop_in_place` definitions across 53 profiles. Count each mono item once
per profile and codegen unit, including repeated instantiations. Match
the Rust direct 8-byte pointer and ignored unit result, then inspect the
concrete DropGlue instance, normalized element type, and generated MIR.
None of the 1,923 instances has empty glue.

| Destructor requirements | Definitions |
| --- | ---: |
| Global RawVec, release capacity only | 223 |
| Global Vec, release capacity only | 138 |
| Global Vec, destroy elements before releasing capacity | 77 |
| Global Box, release storage only | 32 |
| Global Box, destroy pointee before release | 37 |
| Direct destructor call only | 365 |
| Direct destructor followed by field glue | 18 |
| One field needing destruction | 690 |
| Two through ten fields needing destruction | 120 |
| Discriminant selects active payload | 223 |

Classify Global owners first. For the rest, group by SwitchInt, then by
Call and the number of Drop terminators whose normalized type needs drop.
This measures individual definitions. A lowered shim can still import a
destructor that fails elsewhere in the replay.

The linked system heap fixture passes a reserved empty Vec and an
unallocated empty Vec through compiled Rust drop glue. Only the reserved
one may issue SYS_FREE. Vec capacity is at logical offset 0 and the
protected allocation pair is at physical offset 32. RawVec stores its
pair at 16. Zero-length boxed slices and zero-sized pointees own no
allocation.

## Protected projections

For concrete destructors the backend uses rustc's layout and keeps
the generated CLIF branches and direct imports. Each logical pointer
offset gets one out-of-line cell even when variants overlap. Null
niches test the authenticated pair only for equality with zero.
A field can reuse its address when all of its tags line up. Otherwise
the backend projects the field into its own record and copies changes
back after the call. Generated glue uses one projection at a time.
Above 2,048 physical bytes the projection uses a temporary allocation
and holds only its pair in the frame. Allocation failure traps. This
keeps the existing 4 KiB frame limit, including space for spills.

The linked pair test calls the same Rust destructor directly and via a
protected trait-object table. The parent sets both counters before the
two field destructors increment them. Dynamic box glue checks the
nullable drop slot, preserves the owner across PCALL, then checks the
concrete size before freeing storage. Boxed String slices use a 48-byte
protected element stride.

## Replay against 3ade4ed

The unfiltered 121-profile replay matched all 85,848 items by profile,
codegen unit, index and name. All 1,923 entries above lowered. In total
2,673 failures became successes, including 20 separate dynamic drop
definitions. The count rose from 44,505 to 47,178, with 38,670 failures
and no regressions. The remaining drop glue failures are 76 wide slice
definitions and two previously admitted definitions that fail during
record argument lowering. These counts do not establish execution of
every destructor or successful linkage of the guest compiler.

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

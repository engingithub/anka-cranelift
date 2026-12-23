# ADR 0008 · Guest control of a bounded Fabric grant

Accepted for MCPUR2.14 development boots.

[ADR 0007](0007-development-handoff.md) lets startup launch a fixed init.
To exercise guest resource policy, the supervisor must be able to decline,
prepare and retire resources while hardware retains control of physical
extents, ownership, permission changes and outstanding transactions.

## Decision

Keep ROM3's physical layout. Select table version 2 and device mask 31
explicitly with `--fabric-board`. The extra bit delegates one text and
stack pair. Version 1 with mask 15 remains on `--dev-board`. The board
and image must agree. Neither image can upgrade its own grant.

A supervisor store to 0x9058 carries `(expected_generation << 8) | op`.
The 32-bit generation begins at 1. The board supplies identities and
addresses. Invalid commands fail closed.

| op | Required state | Effect |
| --- | --- | --- |
| 1 | Free | Stage a private copy of sealed init text at 0x5000 and a clean 4 KiB stack at 0x7000. Staging exposes no executable mapping. |
| 2 | Staging | Seal the text. No writable alias survives publication. |
| 3 | Sealed | Prepare one RX text and RW/NX stack mapping. |
| 4 | Staging, sealed or mapped | Revoke both banks. Outstanding operations still require retirement. |
| 5 | Revoked | Check both banks before releasing either. Require open gates, no CPU or DMA pins and a representable next generation. Advance together. |

The [controller](../../mcpur2/src/boot/entry/grants.rs) preserves transaction
counters across reuse so a late completion cannot satisfy a new pin.
Launch consumes the prepared banks once. Fetch and ERET require live
banks with the expected owner, extent, generation and permissions.
After launch only revocation is available through authenticated service.
Revocation leaves the saved caller quarantined. A future scheduler needs
independent authority to retire it and select another process.

## Protected root frame

The trusted development profile fixes manifest 0. PFRAME at user PC 4
sets FP and SP to 0x1fe0. The first 16 bytes hold scalar data and the
next 16 hold one pointer. PUNFRAME at PC 48 scrubs the frame, removes
its tags and restores the parent registers before HALT at PC 52.

PLOCAL issues an even register pair from R0 through R10. Its visible
words encode generation and local number, then byte position. Hidden
state binds the pair to the frame and owner. PMOV preserves authority.
PADD allows one past the end. PREAD and PWRITE require an aligned access
of 1, 2, 4 or 8 bytes entirely within the data local. PSTORE and PLOAD
transfer a complete pair through the pointer cell. Reload requires both
word tags, the protected spill record and matching payload. Scalar
writes invalidate the pair even if they reproduce its bits.

The supervisor receives a separate register image. Scalar event reads
cannot export a tagged argument. Returning a scalar in R0 clears its
previous pair tag. See the [implementation](../../mcpur2/src/boot/entry/protected.rs)
and [boot experiment](../../mcpur2/guest-fabric.md).

## Limits

This profile deliberately fixes the root layout and instruction subset.
General frame metadata admission, nested protected calls, heap grants,
live relocation and runtime process recycling remain open. No installed
boot credentials or enrollment authority follow from this grant.

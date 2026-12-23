# ADR 0007 · Development firmware handoff and boot authority

Accepted for the MCPUR2.13 fixed-placement development board. The
installed-system responsibilities below are proposed requirements.

## Decision

Keep ROM1 and ROM2 unchanged. Select ROM3 explicitly with
`--rom --dev-board`. The machine refuses a profile mismatch in either
direction. [DevelopmentBoard](../../mcpur2/src/boot/entry/handoff.rs)
supplies the epoch, permitted device set, link-map entries and backing
pattern independently of the ROM. Its defaults describe one test image.
A different link layout requires a matching board configuration.

Firmware runs at the reset entry of the sealed supervisor image. No
privileged host routine copies the guest data section or clears BSS.
R6 initially addresses a read-only handoff table at 0x9100, SP is zero,
interrupts are masked and the handler vector is unavailable. The private
supervisor stack bank already exists. Startup establishes its live SP.
The table disappears on user launch.

### ROM3 version 1

All numbers are little-endian u64. The 176-byte table is followed by
exactly the declared kernel and init text, in order. Both are independently
sealed and each must contain 1–1024 complete instruction words.

| Byte offset | Field | Development fixture |
| --- | --- | --- |
| 0 | Eight literal bytes | MCP2ROM3 |
| 8, 16, 24 | Kernel size, reset PC, proposed vector PC | 192, 68, 0 |
| 32, 40 | Init size, handoff version | 16, 1 |
| 48, 56 | Board epoch, required device mask | 1, 15 |
| 64, 72 | Kernel code and stack origins | 0x1000, 0x3000 |
| 80, 88 | Init code and stack origins | 0x5000, 0x7000 |
| 96, 104 | Reserved MMIO origin and length | 0x9000, 0x1000 |
| 112, 120, 128 | Writable origin, data length, BSS length | 0xa000, 16, 32 |
| 136, 144, 152 | Init PC, supervisor stack top, physical end exclusive | 4, 0x4000, 0xc000 |
| 160, 168 | Initial data words | 41, 0x1234 |

PCs are byte offsets in the selected code object. Physical page zero
is reserved. Each Fabric bank reserves two 4 KiB pages including the
inactive placement. Only the declared extent is accessible. The board
checks the exact ordered map, including the MMIO hole, before provisioning.
The user's virtual stack stays at 0x1000–0x1fff. Numeric coincidence
with the physical kernel text origin confers no access.

The mask requires launch, timer, UART and vector installation together.
Version 1 accepts only the complete set. A ROM cannot grant a missing
device. The epoch is a test binding with no persistence or replay guarantee.

### Publication order

1. Check sizes, profile, grants, layout and entries before the first fetch.
2. Guest code loads SP, copies the data words and clears BSS through
   Fabric stores. Reads of unwritten bytes fail. Initialization bits
   establish write coverage. The guest is responsible for the values.
3. A single supervisor store to 0x9050 installs the proposed vector.
   Check the selected PC, executable grant, SP and complete write
   coverage before publishing. Refuse early timer arming.
4. Guest code sets up init and arms the timer. Launch rechecks the entry,
   supervisor SP, installed vector, bank readiness, incarnation, event
   slot and mask. The legacy second-slot register is unavailable.
   Only a successful transfer enables user interrupts.
5. Authenticated service code can access the writable bank. Init cannot
   address that bank, the handoff table or vector register.

## Installed boot boundary

This profile trusts operator-selected development code. Sealing freezes
bytes after loading. It establishes no publisher identity. A malicious
image with valid geometry can still run guest supervisor instructions.
Use no production credentials here. There is no installed mode or
automatic fallback from an authorization failure to development mode.

Preserve the separation in Anka's `INSTALLATION_ENROLLMENT.md`,
`KEYCLOAK_DEPLOYMENT.md`, `src/anka64/hosted_boot.rs` and
`docs/SESSION_AUTHORITY_RUNTIME.md`. The native design must allocate
these responsibilities before accepting an installed image.

| Owner | Required responsibility |
| --- | --- |
| Trusted reset firmware and minimal pre-boot software | Start only authenticated bootstrap code before workload authorization. Validate the selected installation, exact artifact and current grant. Fail closed on unavailable authority. |
| Keycloak and enrollment services | Authenticate the person during setup. Require separate local permission, machine binding, provider publication and private confirmation. A login alone cannot enroll a machine. |
| Protected platform services | Supply a protected machine credential handle, trusted time, entropy and rollback-resistant attempt state. Keep private material out of the handoff table and traces. |
| Guest pre-boot drivers and authorization provider | Carry authenticated requests over a device such as a NIC. Reserve and consume a distinct HB117 attempt before each authorized workload launch, including reboot and fallback. Reconcile uncertain consumption before retry. |
| Guest OS | Establish user sessions under SM149 separately. An authorized boot cannot silently sign in a person. |
| MCPUR2 | Enforce hardware access, model devices and transport bytes. Never approve enrollment, invent a boot verdict or choose a fallback. |

These suppliers remain open. The [roadmap](../../mcpur2/os-boot-plan.md#boot-authority--required-for-an-installed-system)
requires recovery and replay tests in .17–.18 and independent enrollment,
two separately authorized boots and revocation denial before .22.

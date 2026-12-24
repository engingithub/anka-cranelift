# HI01 · Who establishes the first authority?

**The current hosted machine delegates the first decisions to trusted host
code.** The installed boot worker can already use host storage, credentials
and sockets before any Anka process runs. No Anka NIC grant enables that
first connection. The native machine needs a small initial authority
independent of the installed workload and the remote provider.

This follows the [reset dependencies](HI01-reset-resources.md). Upstream
paths refer to Anka at `71c7841` with [working file digests and test names](evidence/hi01/initial-authority.json).
Rust paths below start at `src/anka64/`. These are separate working
examples of the mechanisms. They do not form a single native boot trace.

## Existing producers and enforcement

| Step | Producer today | What it establishes |
| --- | --- | --- |
| First installed contact | `hosted_boot.rs:77–88`, `hosted_boot/ipc.rs`, `scripts/setup/boot_worker.py` | Host launches the embedded worker. Machine mTLS inspection and reservation precede opening RestartGuest and constructing the stored download transport. |
| Physical placement | `fabric.rs:128–166`, `system_image.rs:252–347` | Fresh Fabric has empty object, domain, agent and placement tables. The trusted loader allocates, places, zeroes, initializes and optionally seals objects. It resolves image indices to object IDs, constructs BootInfo and supplies a Kernel. The caller invokes boot. A sealed image still needs authenticated provenance. |
| Domain and authority | `os.rs:2136–2281`, `fabric.rs:510,1076` | Kernel::boot validates image, grants and virtual ranges, creates the init domain and requests RX, optional literal read and explicit grants. Fabric enforces object kind, state, bounds and permission. A virtual map alone conveys no access. Supervisor privilege alone cannot satisfy a missing domain grant. |
| Address translation and execution | `os.rs:1375–1477` | prepare_process allocates stack and trap storage, requests RW and RX respectively, constructs a user core and installs code, literal, stack, trap and extra mappings, PC, SP and vector. The trap stub starts with HALT. This is process setup under a hosted kernel, distinct from starting that kernel. |
| Protected program | `pointer_frames.rs:50`, `os.rs:1434–1477`, `core.rs:478` | For a PFRAME image, derive metadata from sealed bytes, register the CPU agent and admit the program. MCPUR checks user privilege, call metadata, mapped bytes, Fabric fetch permission and stack ownership. Selected startup may require a protected launcher. This user-mode admission operation cannot itself establish the first supervisor. |
| Device | `os.rs:1660,1741`, `fabric.rs:866` | Trusted kernel code registers a NIC controller against a device object and generation. Installing device rights checks the registered kind, creates a Fabric authority and publishes a process handle, rolling it back on installation failure. The generic unregistered-device path uses a broader defined-bit mask. Require a known live binding for startup. |
| Buffer | `os.rs:1562`, `os/compiler_retry/service/frame_port.rs:50–80` | The example constructs a separate copy domain with RW buffer and write-only length access. The driver maps only the read-only length as extra data. Its NIC RX/TX handle and bounded RW memory handle are installed separately after boot. Neither substitutes for the other. |

These constructors operate on trusted Rust state. For example, Fabric::grant
takes a destination domain and object range without a guest caller argument.
Translating it into a command available to arbitrary guest software would
lose the caller boundary. Preserve the current visibility and reuse Anka's
loader, kernel and driver logic. HI02 should identify exactly which operations
need hardware-backed caller checks.

## A boot result is insufficient evidence

The [probe](../scripts/audit-hi01-initial-authority.py) inserts one test
in a temporary copy of Anka. It seals a PFRAME image without its manifest
and supplies an otherwise valid boot descriptor. The observed sequence was

1. Kernel::boot returned Ok and created one process slot.
2. The slot already reported ProtectionFault before the scheduler ran.
3. A second boot returned AlreadyBooted. Running the scheduler left the
   fault result intact.

The protected preparation error finishes the process inside prepare_process.
The caller then sets booted. Earlier descriptor rejection can leave the
kernel available for a valid boot. These outcomes require distinct recovery
handling. A native startup test must observe admission and the authorized
first fetch, and separately verify exclusion of a failed incarnation.
This result establishes no unauthorized execution.

## Proposed native ownership for HI02

1. **Board reset hardware and Fabric** establish one fixed, isolated
   supervisor context with authenticated or immutable startup code,
   private writable storage, a fault stop and a bounded path to board
   resources. Other CPUs and DMA remain fenced. The board must supply
   the first mapping before firmware can execute an instruction.
2. **Trusted startup software** selects authenticated installation inputs
   and uses only board-authorized storage, credential, time, entropy and
   transport operations. If a NIC is used, bind a specific controller,
   driver domain and bounded buffers before enabling it. An isolated
   transport endpoint could avoid a full network stack at this stage.
   Who supplies each binding, its lifetime and how it is revoked must
   become an architectural contract.
3. **Provider and native kernel** retain separate jobs. Provider state
   authorizes a particular attempt. Trusted software validates the reply,
   persists intent, reserves and consumes under HB117 ordering. The
   kernel creates process mappings and delegates scoped authority under
   Fabric enforcement. Keep workload dispatch closed through final
   admission. Fence outstanding I/O before reclaiming storage and retain
   only the narrowly scoped channel needed for continuing checks.

[MCPUR2 board reset](../mcpur2/src/boot.rs) already constructs and checks
a sealed bank, separate stack, agent, domain and map identity.
[ROM3](adr/0007-development-handoff.md) supplies development startup.
In anka-qemu at `a9f19c3`, `qemu/standalone/hw/anka64/test.c:118–185`
loads a host-selected image, initializes the experimental resource tables
for that profile and starts the linked supervisor at 0x4000. These are
development precedents. Neither board demonstrates installed trust.
No new ISA operation or K4L.3b port is approved here.

## Host Keycloak, external URLs and the machine provider

There are three different endpoints.

| Endpoint | Existing behavior | Consequence for QEMU and FPGA |
| --- | --- | --- |
| Keycloak issuer | `scripts/setup/login.py:45–64` accepts a trusted HTTPS issuer with a realm path, optional port and pinned CA bundle. | A host service or configured network URL can serve enrollment if reachable with matching issuer and TLS identity. Keycloak and its database stay external. |
| Browser redirect | `login.py:124–130` uses IPv4 loopback with the registered callback port. | A browser on the host returns to the host. Keep the setup listener there or explicitly design a protected handoff if the client moves into the guest. Changing the issuer alone does not move the callback. |
| HB117 machine provider | `boot_worker.py:25–49` selects loopback with TLS name localhost and a separate endpoint pin. | A guest needs an explicit route or reviewed deployment profile for this provider even if the Keycloak issuer is already reachable. |

An offline validator check accepted both `https://host.example:8443/realms/anka`
and `https://identity.example/realms/anka` with a temporary CA. Both produced
the same loopback callback for the same port. No live issuer was contacted.

### Reuse Anka's Podman deployment

Follow `~/git/cee/anka/KEYCLOAK_DEPLOYMENT.md` and `SETUP.md`.
The following paths describe alternatives, not a sequence to rerun on an
existing lab.

- **Fresh browser lab.** `scripts/setup/podman_lab.py start` prepares
  Keycloak 26.8.1 and PostgreSQL 17, records image IDs, creates a private
  network and persistent database volume, waits for pg_isready and probes
  realm HTTPS. PostgreSQL has no host port. The documented Keycloak
  mapping is 127.0.0.1:9444 to container 8443 with localhost certificate
  names. A guest-visible hostname needs appropriate routing, trusted CA,
  certificate names and matching issuer configuration.
- **Retained enrollment lab.** Once the enrollment-upgrade directory
  exists, use `scripts/setup/keycloak_enrollment.py status` for inspection
  and its documented `apply` operation for authorized reconciliation or
  restart. Legacy resume/status refuses upgraded state. The upgrade
  reuses the selected database and checks pinned inputs. Avoid creating
  a replacement lab to restart the existing one.
- **Disaster recovery.** `scripts/setup/backup_keycloak.py` handles
  Keycloak lab state, container images, PostgreSQL globals and dump under
  `~/AnkaBackups`. Keep the material outside Git. A completion marker
  alone cannot establish recoverability. An isolated restore needs a
  separate empty database and operator review of the recovered selection.
  Machine identity, credential issuer, provider records and consumed boot
  attempts are separate. Restoring Keycloak cannot rewind their authority.

## Checks and remaining work

Run `python3 -B scripts/audit-hi01-initial-authority.py` from anka-cranelift
with cached Cargo dependencies. Compare its JSON with the linked evidence.
The staged run passed 59 upstream checks plus the new admission test.
Six MCPUR2 library tests covered first fetch, stack separation, incomplete
images, descriptor substitution, unavailable resources and revoked bindings.
Staged Anka setup suites passed 8 Podman lab, 13 backup and 31 enrollment
tests using fixtures. No actual Podman deployment, restore or native
provider connection was attempted.

Next trace a startup driver's exact binding from registration through
first transfer, cancellation, DMA retirement and reset. Establish which
authority survives a fault and which must be destroyed before a retry.
Include an absent controller, stale generation, interrupted publication
and pending completion. Keep first-dispatch exclusion under preemption
and later user sessions in the HI01 inventory.

**Reproduction note.** During the audit the upstream working tree gained
`scripts/audit-anka110-pp136-workspace.py`. The final comparison differed
only in the aggregate scripts digest. Rust inputs still matched. No tracked
changes appeared under setup, keycloak or enrollment_provider. The evidence
retains the actual staged input digests.

See the [device authority trace](HI01-device.md) for DMA retirement,
cancellation, fault recovery and reset experiments.

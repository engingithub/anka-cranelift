# Hardware Fabric precedents for Anka64

**Finding.** A processor can check object authority, an interconnect can
carry trusted identity, and a peripheral can reject a request locally.
Published machines demonstrate each of these mechanisms. The strongest
precedent for the hardware/software split is Masur23. For object addressing,
the Intel iAPX 432 is closer. For a working FPGA DMA path, start with the
CVA6 IOMMU. None of the reviewed implementations establishes the complete
Anka contract across CPU, DMA, protected pointers and movable objects.

This is a targeted engineering survey for [MCPUR-2](README.md). It
distinguishes fabricated devices, FPGA demonstrations, RTL projects,
emulators and simulations. Measurements belong to the cited configurations.
We have not synthesized these designs or independently reproduced their
benchmarks.

## 1. Who chooses policy and who enforces it?

### M³ and Masur23 · software configures, hardware enforces

The [original M³ paper, ASPLOS 2016, sections 3–4](https://os.inf.tu-dresden.de/papers_ps/asmussen-m3-asplos16.pdf)
puts a data transfer unit between a processing element and the network.
The kernel configures memory and messaging endpoints. Subsequent permitted
transfers can proceed without kernel intervention. The evaluation used a
simulator for the richer design. Earlier Tomahawk silicon implemented a
subset.

The [Masur23 paper, NorCAS 2024, sections III–IV and Table I](https://www.barkhauseninstitut.org/fileadmin/user_upload/Publikationen/2024/NorCAS2024-Haas-TrustworthySilicon.pdf)
reports a fabricated 22 nm multiprocessor. Communication starts disabled.
A dedicated kernel tile programs capabilities in endpoint registers.
Trusted Communication Units (TCUs) mediate transfers, including remote
memory operations. The authors report 10.7% of total die area for TCUs.
Full processing tiles need storage for endpoints, translation and queues.
Interface tiles can omit much of it. That percentage cannot predict
Anka FPGA resource use.

**Anka decision.** Start with a single protected table and a serialized
controller. Give each CPU or device port a trusted identity. The guest
kernel requests changes through a constrained interface. The controller
enforces the permitted changes and every affected access. M³ isolates
inter-tile communication. Anka also needs checks for local CPU accesses.
We need no dedicated kernel core to test this split.

## 2. How does a CPU find an object and detect stale authority?

| Precedent and evidence | Mechanism | Implication for Anka |
| --- | --- | --- |
| [Colwell et al., Intel iAPX 432 analysis, figures 2–3](https://www.princeton.edu/~rblee/ELE572Papers/Fall04Readings/I432.pdf) · commercial processor analysis | An access descriptor selected from a capability list identifies an object through a directory and object table. On-chip caches reduce the cost of indirection. | Keep identity distinct from placement. Count dependent table reads and misses before optimizing. A capability cache creates an invalidation obligation. |
| [Watchdog, ISCA 2012](https://people.cs.rutgers.edu/~santosh.nagarakatte/papers/isca12_watchdog.pdf) · x86-64 simulation | Pointers carry an allocation key and a location holding its current lock value. Invalidating that value causes stale keys to fail on access. | Compare the lifetime named by the request with protected live metadata. Define an exhaustion rule so reused identifiers cannot revive old references. The paper supplies no FPGA timing result. |
| [CHERIoT, sections 3.3 and evaluation](https://www.microsoft.com/en-us/research/wp-content/uploads/2024/02/cheriot_complete_memory_safety.pdf) · processor implementation and FPGA measurements | Capability bounds and tags provide spatial protection. A capability load consults a bitmap indexed by its base. Revoked capabilities lose validity before register writeback. Quarantine and sweeping govern reuse. | Separate spatial checks from lifetime checks. A capability-load filter alone cannot establish Anka's commit-time rule for a request already in flight. |
| [Cornucopia Reloaded, ASPLOS 2024](https://www.microsoft.com/en-us/research/wp-content/uploads/2024/02/revocation3-paper.pdf) · evaluation on Arm Morello silicon | Hardware load barriers cooperate with software heap revocation to reduce pauses during sweeping. | Any deferred revocation scheme needs an explicit reuse condition and tests for pause time and memory traffic. |

For an accessible FPGA reference, [lowRISC Sonata](https://github.com/lowRISC/sonata-system)
integrates CHERIoT Ibex. Check the selected board's [revoker configuration](https://cheriot.org/book/adding_a_new_board.html)
before assuming hardware sweeping. Anka can retain generation comparisons
without adopting CHERI's pointer representation or allocator.

## 3. How do devices and the bus participate?

**DMA translation on FPGA.** The [Zero Day Labs RISC-V IOMMU implementation](https://github.com/zero-day-labs/riscv-iommu)
connects PULP DMA engines through an arbiter to a translation unit on a
CVA6 SoC. The team reports Genesys 2 FPGA validation with bare-metal tests,
Linux and the Bao hypervisor. Device context, translation and fault reporting
are useful models. A valid page mapping alone cannot authorize an arbitrary
byte range inside an Anka object.

**Burst admission in RTL.** [PULP AXI IO PMP](https://github.com/pulp-platform/axi-io-pmp)
explains how 4 KiB protection granularity exploits the AXI restriction on
crossing a 4 KiB boundary. Anka can have two objects inside that page.
Validate the whole logical interval before issuing the first write beat.
For an initial implementation, reject unsupported burst modes or lengths
before issuing anything. A RAM write, an atomic exchange and a device
register write require distinct commitment rules.

**Peripheral register protection.** [OpenTitan RACL](https://opentitan.org/book/doc/contributing/hw/racl/index.html)
carries a role in TileLink user bits and enforces read/write policies at
the destination. For Anka, the port must establish the requester's identity.
A DMA descriptor cannot assert that it belongs to the supervisor. Give
Fabric management registers their own checks. Ordinary RAM authority
must never imply permission to update the authority tables.

**Emulation precedent.** [QEMU's RISC-V IOMMU](https://www.qemu.org/docs/master/specs/riscv-iommu.html)
models both PCI and platform devices. QEMU's [memory API](https://www.qemu.org/docs/master/devel/memory.html)
can represent backing RAM and MMIO. Anka-specific checks must cover
instruction fetch, translated execution, CPU operands and DMA. A successful
translation cached before a revocation cannot license later execution.
Keep the first emulator uncached and make the same guest tests portable.

## 4. The key issue for Anka is the time of commitment

The [RISC-V IOMMU software guidelines](https://docs.riscv.org/reference/iommu/v20250620/iommu_sw_guidelines.html)
distinguish invalidating cached translations from ordering earlier I/O.
An IOFENCE.C can request completion to a global ordering point for reads
or writes already processed by the IOMMU. Account separately for requests
still upstream. This is a useful design precedent for Anka's completion
contract.

In [Anka b1c0b09](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L299),
moving an object updates its placement. Revocation changes its generation.
[Translation and precommit](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1196)
save a physical address, then recheck authority and physical bounds.
The [schedule interface](https://github.com/engingithub/anka/blob/b1c0b09/src/anka64/fabric.rs#L1349)
allows moves between phases. The inspected precommit code uses the stored
address. A valid generation alone does not certify a current placement.
The [follow-up investigation](placement-investigation.md) reproduced
the old address in five reference schedules. The [controller tests](device-placement.md)
required an explicit host move. The completion contract remains open.

**Proposed first implementation.** Serialize access and authority updates
through one controller. Hold placement stable until the admitted operation
finishes. Delay acknowledgement of a conflicting move or revoke until the
earlier operation drains. Do not block the controller indefinitely on a
device that can stall. Specify timeout, containment and the point at which
a downstream side effect becomes irreversible. For a later pipelined
design, compare a placement version as well as lifetime, or pin the binding
until completion. Protect against version reuse.

| Test to run on MCPUR-2, QEMU and RTL | Observable acceptance criterion |
| --- | --- |
| Eight-byte write starting four bytes before the end of RAM or of the granted subrange | Fault before any byte changes, including when the next range is valid |
| CPU and DMA access the same object under different grants | Each decision follows its own authenticated requester and complete span |
| Move between translation and commitment | Either finish under the pinned old placement before acknowledging the move, or abort and revalidate. No write into reassigned storage |
| Revoke with pending DMA, then reuse storage | Once revocation completes no old transfer can affect the new owner |
| Revoke executable authority after a translation cache hit | No subsequent instruction executes on stale authority after the defined synchronization point |
| Deny an MMIO write | No downstream write strobe or device side effect |
| Downstream error after a multi-beat write starts | Distinguish a bus failure from pre-admission denial. Claim rollback only if the hardware can provide it |

## 5. Next steps

1. Specify request identity, object and range, operation, authority and
   placement versions, outcome, and exactly when updates take effect.
   Define reset ownership and the privileged table-management interface.
2. Model two requesters, one object, two placements, an outstanding transfer
   and a conflicting update in Kleis. Check progress under stated device
   assumptions and forbid post-acknowledgement use of a stale binding.
3. Execute the same schedules on the reference and the independent emulator.
   Record fault, committed bytes, device effects and acknowledgement order.
4. Synthesize the serialized controller first. Report LUTs, flip-flops,
   BRAM, maximum frequency, latency and worst-case update delay before
   deciding whether to add caches, parallel comparators or more ports.

These are proposed research and conformance tasks. The independent
host Rust build remains the scope of MCPUR2.02.

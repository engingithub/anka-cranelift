# K4L · Native process launch and authority delegation

**Audit and proposed implementation order.** K4B remains the last native
level 5 result. Start with Anka's existing scalar launch supervisor and one
protected child. The first instruction fetched by the child is the observable
boundary. Trace both the authority that allowed it and the cases that must
prevent it.

Audited the existing local `~/git/cee/anka` tree based on
`e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13`, including local edits
to core.rs and the toolchain. Source paths below are relative to its
`src/anka64/` directory. References describe this working tree.
[Native acceptance criteria](../mcpur2/os-boot-plan.md#native-binary-acceptance)
and [K4B evidence](K4B.md) define the comparison baseline.

## What changes the design

1. **Anka already has a guest launcher.** In `dev_runner.rs:951`,
   `build_spawn_supervisor` emits Anka instructions. It loads an artifact
   address, code size and literal offset from sealed control data, passes a
   nonzero R8 layout address, executes TRAP for SPAWN, then WAIT on the
   returned handle and EXIT. Zero grant and map counts still take the
   **extended** path here. Porting only default spawn would miss this runner.
2. **The caller matters.** `os.rs:2876–2910,2979–2985,3018` checks the
   application envelope first. The protected dispatcher reads the saved
   syscall image and rejects unsupported calls with ProtectionFault.
   SPAWN and lifecycle WAIT are scalar calls. NE147 event WAIT and delegation
   are separate operations on the native-event interface.
3. **The restricted application realm is narrower.** In
   `os/application_run.rs:11–63` the initial pair is scalar init and a heap
   cleanup worker. Only init can attempt the single spawn. The gate marks
   the attempt before handling it. The protected allowlists omit native
   events, and the realm excludes a timer and registered devices.
   Keep the general scheduler, K4B preemption and NE147 tests separate
   from this profile. Do not relax the allowlist to combine demonstrations.
4. **Staging, permission to run and successful execution differ.** Anka
   can prepare a private child before a stored-image admission decision.
   It can also publish a process that immediately faults during protected
   admission. A returned handle alone cannot prove any user code ran.

## Authority from the original source to first dispatch

| Source and decision | What crosses the boundary |
| --- | --- |
| Initial enrollment and installed boot, `hosted_boot.rs` and `os/compiler_retry/publication/consumer/published/storage/restart.rs` | External Keycloak signs in the person for enrollment. Local approval and machine binding are separate. Each installed boot needs a current, consumed attempt for the installation and selected image. Reboot uses machine credentials. User sessions remain separate. See [boot requirements](../mcpur2/os-boot-plan.md#boot-authority--required-for-an-installed-system). |
| Development ingress, `dev_monitor.rs`, `dev_shell.rs:253–358` | The explicit host action provisions developer permission. Ingress requires development mode and ingress authority. Placement, initialization, sealing and registration bind the exact generation. Registration alone creates no executable grant. |
| Development execution, `dev_runner.rs:182–209,393–619` | Execution permission enables presentation of that exact artifact. Verify registry and placement, build virtual layouts against the full image, reserve storage, seal transient supervisor and control objects. Present RX for code, READ for the control object and separate READ for a literal tail. Input, socket and frame authorities have independent gates. Host tokens stay outside guest registers. |
| Stored execution, `os/compiler_retry/publication/consumer/published/storage/launch.rs:109–205` and `launch/authority.rs:35` | Default policy denies. Check custody, retrieval budget, geometry, boot realm, owner, launch revision and reservations. Stage through ordinary spawn. Immediately before dispatch recheck original read evidence where applicable, dependencies, image, enrollment, exact artifact generation, identity and execute evidence, fresh time and increasing challenge. Commit revision, challenge and active state together. Preserve consumed authorization on later execution failure. |
| Kernel boot, `os.rs:2136–2282` | Kernel::boot accepts a trusted BootInfo once. It validates sealed image, entry, grants, object bounds and mapping overlap, creates a domain and installs root grants before preparing init. A BootMap names a virtual range. Access still requires a covering Fabric capability. BootInfo is downstream of the decision about who may launch. |

A development board may supply explicitly recorded **root** objects and grants
for init. The native test must show that removing one required grant prevents
execution. A host-created child or an environment variable saying that a
child is authorized would bypass the operation under test.

## Spawn, admission and collection

| Register | Meaning at SYS_SPAWN (7) |
| --- | --- |
| R1, R2, R3 | Parent virtual address of code, byte count, literal start relative to the image or zero |
| R4, R5 | Parent address and count of SpawnGrant records |
| R6, R7 | Parent address and count of SpawnMap records |
| R8 | Parent address of SpawnLayout or zero for default layout |
| R0 after return | Parent-local lifecycle handle, or u64::MAX on rejected construction. Zero can be a valid first handle. |

* `os.rs:3363–3538` chooses default construction only if R5, R7 and R8
  are zero. R4 and R6 are then ignored. Resolve code through the parent
  mapping, check sealing and literal geometry, find one current covering RX
  capability and a separate covering READ capability if needed. Derive
  into a fresh domain. A failed derivation destroys that provisional domain.
* `os.rs:582–613,1302–1332,3538–4041` limits grants and maps to 64
  each. Copy each nonempty table and explicit layout through readable
  single-entry mappings. Each record has five little-endian u64 fields.
  Grant fields are parent address, offset, size, permissions and reserved.
  Map fields are child address, parent address, offset, size and reserved.
  Layout fields are code base, stack base, stack bytes, trap base and
  reserved. Reserved words must be zero. Check permissions, nonzero spans,
  checked arithmetic, page alignment of stack and trap, minimum 4096-byte
  stack and the configured upper bound from compiler stack and tracked
  bytes. Reject overlaps and maps lacking a single prospective covering
  grant, including implicit code and literal authority where applicable.
* `fabric.rs:787–818,1054–1068` checks capability validity, kind, bounds,
  subset permissions and protected stack ownership. The kernel chooses
  the parent and requested delegation. Fabric enforces the derivation.
  Adjacent capabilities cannot be combined to authorize one range.
* `os.rs:1375–1487` prepares fresh or scrubbed stack and trap extents,
  grants stack RW and sealed trap RX, sets maps, SP and vector, binds the
  next process identity and validates protected metadata. `os/application_entry.rs`
  binds exact object, generation, geometry and selected entry. A callable
  entry uses a real CALL to establish return authority. A direct entry has
  no implicit caller. The hosted trap HALT is a rendezvous with Rust.
  Native execution needs guest dispatch and ERET on the real event path.
* `prepare_process` installs owned resources and finishes a failed protected
  admission with ProtectionFault. Preserve that distinction from a failure
  before child creation. Keep a trace of child state, first fetch, handle,
  result and cleanup even on negative runs.
* `os.rs:225–246,1835–1895,1960–2016,2497,4043` separates the process
  key (slot and generation) from a parent's lifecycle table index and
  generation. SYS_WAIT (8) resolves R1 in that parent's table. A running
  child can block the parent. A collectible zombie yields the tag and detail
  in R0 and R1 once. Tags are 0 for exit, 1 for supervisor fault, 2 for
  protection fault, 3 for forced termination and MAX for invalid handle.
  Only exit carries a nonzero detail. Respect native_reap_ready before
  reclaiming resources. Retire exhausted slots and skip exhausted handle
  generations. Never wrap them into live identities.

## Delegation paths to keep distinct

| Mechanism | Authority and delivery |
| --- | --- |
| Spawn grants | Derive memory authority from the parent into the fresh domain. Mapping alone grants nothing. No mailbox transfer or event ID is implied. |
| SYS_SEND_CAP (11), `os.rs:4388` | Resolve the sender's exact capability handle and backing authority, current destination key and requested subset. Check receiver slot, delivery route and identity capacity before committing. Memory carries a subrange. Device authority carries typed rights and zero spatial fields. Preserve fresh identity, receiver handle and message together. Later rollback may consume monotonic IDs but must leave no live orphan. Sender drop or death does not automatically revoke the transferred device grant. |
| SYS_NATIVE_EVENT (38), `os/native_events/syscall.rs:38–87`, `os/native_events.rs:282–345,430–474` | Operation 0 creates an endpoint and root grant. Operation 5 takes source grant in R2, recipient slot and generation in R3–R4 and rights in R5. Check scalar kinds, live recipient, caller ownership, DELEGATE, nonzero subset and live target. The new grant belongs to the recipient. The syscall returns its ID to the **caller**. The recipient still needs a defined channel to learn that identifier. POST is 1 and event WAIT is 4. Recheck wait owner, context, endpoint, grant, cursor and applicable session access on wake. |
| SM149, `os/native_events/session_authority.rs:403–413,485` | Bind actor, session, scope, lineage, depth and revocation. A session grant, process key, lifecycle handle and event grant are different authority records. |

[K4B](K4B.md) compares WAIT and POST with an independent Anka oracle.
The native projection starts with two admitted banks and fixed grant IDs.
It does not exercise the guest creation or delegation calls. A supervisor
writing the same IDs into a launch page would leave this gap open.

## Questions to settle before broadening the port

* **How does the delegator learn the recipient key?** SPAWN returns a
  lifecycle handle. Operation 5 requires a ProcessKey. Scalar RECV reports
  the sender key in R4–R5 (`os.rs:2946`), and SEND_KEY and RECV_WAIT
  support exact peers. A message needs an authenticated association with
  the intended child. The first sender to arrive is insufficient. The
  protected allowlist also excludes these raw mailbox calls. Trace the
  intended service rendezvous before promising protected cross-process
  ID delivery. Keep this open if no existing interface fits.
* **Which mapping is being checked?** In `create_child_with_env`, both
  descriptor loops resolve the base, compute an object offset and check
  that the shifted virtual span resolves in one entry. They discard the
  identity returned by that second lookup. The single covering capability
  check remains. Establish intended behavior when the shifted start lies
  in a different entry before treating the comment about the same mapping
  as a proved invariant. The adjacent-span rejection test covers a
  different case. No upstream change or runtime defect is claimed here.
* **Where are resource failures reported?** The hosted preparation code
  assumes several placement and grant operations succeed and uses a HALT
  vector. Document the reference resource preconditions. Bound the first
  machine profile to those preconditions, then specify explicit failure
  and cleanup for native resource exhaustion. Keep these decisions
  separate from the source's admission-fault result.

## Implementation plan, pending review

| Step | Work and completion evidence |
| --- | --- |
| K4L.1 · Reference launch | Capture the existing build_spawn_supervisor bytes, sealed control data, virtual layout, exact artifact identity and root grants from a temporary copy using the developer runner. Record first child fetch, parent and child identities, handle, WAIT pair, exit and reclaim. Include missing RX, missing literal READ, stale generation, bad layout and rejected protected entry. Identify where each denial occurs. |
| K4L.2 · Hardware and guest boundary | Give the guest supervisor a root domain and the sealed objects. Implement hardware operations for checked domain creation, derivation, mapping installation, isolated context creation and retirement in MCPUR2 and standalone QEMU. Bind handles to actual objects and generations. The kernel selects policy, validates layout, owns process tables and schedules. Reject wrong owner, stale generation, replay and attempts to execute an unpublished context. No host-selected child bank or preloaded child grant IDs. |
| K4L.3 · Native SPAWN and WAIT | Port the extended zero-extra-descriptor path with explicit layout first. Compile the applicable Rust kernel logic with rustc_codegen_cranelift and the existing Anka backend. Inventory unsupported CLIF operations before lowering. Keep the original scalar launcher and protected payload. Execute actual TRAP, block or collect on WAIT, ERET and reclaim. Compare immediate and delayed exit, faults, foreign and twice-used handles, and generation reuse with K4L.1. |
| K4L.4 · Initial delegation | Exercise the default path and nonempty descriptor tables in a general kernel profile. Prove the child can use a narrow grant and cannot access outside it. Cover split spans, amplification, invalid permissions, conflicting ranges, arithmetic overflow and late derivation failure. Check rollback and absence of runnable children on construction rejection. |
| K4L.5 · Event delegation | In a profile permitting NE147, execute CREATE and DELEGATE through TRAP. Trace recipient discovery and ID delivery separately. Verify POST succeeds only for the current recipient, reject zero or excessive rights, wrong owner, stale recipient and re-delegation without DELEGATE. Repeat K4B wait, revocation and interruption with allocated IDs. Keep SYS_SEND_CAP, device transfer and session lineage as separate conformance work. |
| K4L.6 · Stored launch gate | Reproduce the private staging and first-dispatch commit with recorded test authority. Check revocation between staging and dispatch, stale revision, replay, missing trusted time, failed cleanup and budget conservation. Installed machine boot and live external enrollment remain separate milestones. |

**Progress.** [K4L.1](K4L.1-reference.md) captured the hosted reference.
[K4L.2](K4L.2-launch.md) verified one reusable slot. The
[K4L.3 process and memory audit](K4L.3-process-memory.md) supersedes
the original K4L.3 row above. Begin with two concurrent children in
the general scheduler. Relevant locations are `verification/reference/k4l/` and
`scripts/check-k4l.py` for the temporary reference and compiler driver,
`docs/evidence/k4l/` for immutable artifacts, then `mcpur2/src/boot/entry/`
and `mcpur2/tests/` for machine support and tests. The sibling emulator
uses `qemu/standalone/{hw,target}/anka64/` and its standalone checker.
Keep changes out of the existing Anka tree unless explicitly requested.

For each executable slice, require the five [acceptance levels](../mcpur2/os-boot-plan.md#native-binary-acceptance).
Parse AOM and protected metadata, link with ankald and record relocations
and hashes, compare against Anka's source and MCPUR, then replay the same
linked bytes on MCPUR2 and standalone QEMU with both bridges disabled.
Record the supervisor, kernel and user images separately. Compare grant
ranges, permission failures, first fetch, result lanes, process state and
remaining resources. Any negative mutation belongs in a separate copy.
Report any hand-adapted logic separately from compiled source. Rerun the
earlier K3 through K4B regressions before claiming level 5.

## Source verification

Ran **236 distinct Rust library tests**, all passed, using an isolated copy
of the current local source, configuration, scripts, theories, examples and
userspace. The source and configuration trees matched the originals after
testing. This was a focused hosted regression. No live Keycloak login, native
K4L execution or formal proof was performed.

| Filters | Passed | Main coverage |
| --- | ---: | --- |
| First command | 153 | Development permissions, protected entry, spawn, handles, cap transfer, device rights, native events |
| Second | 45 | Boot rejection, reclamation, restricted realm, session scope |
| Third | 14 | Stored launch and restart admission, revocation, replay, budget and challenge |
| Fourth | 24 | Exact peer receive, narrow execute authority, entry binding |

Run in a disposable copy containing the local Cargo files and dependencies.

```sh
cargo test --offline --locked --lib -- p82_ p84b p92a_ p92b_ p92c_ p93a_ p93h1_ p93h3_ p108_input_bridge ne147_ tc123_ s6_child_authority_ s7_overflow_grant_ --test-threads=2
cargo test --offline --locked --lib -- p80e_ p83b_ p83c_ c2_run_ sm149_ --test-threads=2
cargo test --offline --locked --lib -- sr110_live_kernel_ rr110_boot_ rr110_shared_launch_ --test-threads=2
cargo test --offline --locked --lib -- p92e1_ s5_narrow_exec c4_startup_selection --test-threads=2
```

Selected source fingerprints (SHA-256) for drift review

```text
0e77a6d45b738581cf9d6619996571c4c3a5afb7200086cf4da100f5849ddad4  src/anka64/os.rs
6c7d02796870301f1582401671867c82792067db8658a03d0250474118e7e960  src/anka64/core.rs
6ed295815b389e6a4578d209897071f5826ba3384fce6be8f2c92111c2ab7be3  src/anka64/fabric.rs
d8d1cb9431728a513b09478b46e83a38ac9c85babe7370a90dafd3bb79d8c269  src/anka64/dev_runner.rs
b86da1d0017c2253e966db693bd94dd3c57c52261b43ea46909e414f2b25fde9  src/anka64/os/native_events.rs
3a915005a2bbc5d5feaa0736b1dd7fae2df5e704245b910ef3654b7a8c70c291  src/anka64/os/application_run.rs
82d969db996596b7883ee9b54644bcabe73930fbb0549337ff0635a5e48ebf2b  src/anka64/os/compiler_retry/publication/consumer/published/storage/launch.rs
```

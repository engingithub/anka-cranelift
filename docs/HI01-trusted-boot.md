# HI01 · From enrollment to the first authorized fetch

**The machine boot decision and the child execution decision occur at
different times.** In installed hosted boot, Anka consumes an external
attempt before starting the precompiled bootstrap. For the selected
application, a trusted supervisor executes SPAWN and the kernel derives
child grants **before** final execution approval. The runner controls
when that child can execute. The native port must preserve that ordering
under preemption, including the interval when a child already has RX.

This is a continuation of the [HI01 inventory](HI01.md). All upstream
locations refer to the [pinned Anka working files](evidence/hi01/default.json)
at `65c193f` plus the recorded local changes. Rust paths below start at
`src/anka64/`. Storage paths start at
`os/compiler_retry/publication/consumer/published/storage/`.

## Who authorizes what?

| Decision | Source of authority | What it establishes |
|---|---|---|
| Personal sign-in | External Keycloak and the operator-selected login profile | Fresh person identity for setup. Login alone leaves the machine unenrolled. |
| Enrollment | Signed local approval, holder evidence, the live Rust owner and external enrollment provider | Binds the accepted installation and machine credential to the enrollment record. |
| Boot selection | Provider root administrator | Grants the enrolled machine a bounded selection of runtime, bootstrap, target and policy. |
| One installed boot | Enrolled machine credential over mTLS plus current provider state | Reserves and consumes a specific attempt. An ordinary reboot needs fresh machine authorization, without a browser login. |
| Bootstrap execution | Current consumed boot, selected bootstrap and retained custody | Runs the precompiled downloader under a separate admission check. |
| Target execution | Current image and read evidence, execution grant, exact owner, realm and fresh launch challenge | Allows first dispatch of that staged target. |
| Development execution | Explicit action inside the trusted developer host | Presents a registered artifact to the ordinary spawn path. It cannot satisfy the installed provider's boot checks. |
| User session | Session membership and grants under SM149 and NE147 | Controls subsequent user and service actions. Boot success alone does not authenticate a terminal user. |

### Enrollment and the external boundary

1. `setup.rs:228–235` distinguishes preparation, login, issuance and
   handoff. `scripts/setup/login.py:124–222` binds the browser callback
   and PKCE flow to the selected issuer and checks token signature,
   audience, nonce and time. `scripts/setup/holder_login.py:20–115`
   separately handles holder login and redemption. Keycloak remains
   external. Preflight, the administration lab and boot readiness are
   separate commands in `src/main.rs:29–51`.
2. `scripts/setup/publication.py:90–122` observes the proposal, reserves
   and commits through the provider, checks the whole reply and writes
   the receipt and inventory. The setup owner requires private confirmation
   (`setup.rs:120–157`). Offline copies cannot authorize another boot.
3. `scripts/enrollment_provider/boot_authority.py:43–110` distinguishes
   the provider root that grants or migrates the selection from the
   enrolled credential allowed to use it. Regrant preserves the sequence.
   Runtime migration checks the predecessor and preserves image selection
   and attempt history. No guest instruction issues this external grant.

### Reservation, consumption and freshness

`src/main.rs:32–33` → `setup.rs:267` → `hosted_boot.rs::run` →
`hosted_boot/ipc.rs::Pipe::open` → `scripts/setup/boot_worker.py::Session`.
The current hosted implementation depends on the selected runtime and
worker, trusted paths, filesystem custody, clocks, a machine key and a
live provider. A local lock serializes this installation. The provider
owns the durable sequencing decision.

| Transition | Inputs, commit and denial |
|---|---|
| Inspect and reserve | Worker lines 51–104 check installation, receipt, credential, runtime, CA, dependencies and both images. It inspects the current selection, persists intent and requests the next serial with fresh nonce and incarnation. The provider checks version, scope, budget and deadline before reserving. |
| Admit the bootstrap | `hosted_boot.rs:23–58` reconstructs the exact request and implements the trusted evidence adapter. `restart.rs:144–199,226–235` and `authority_persistence.rs:84–92,156–172` bind the selected target hash, enrollment, policy, caller, attempt, head, local realm and bootstrap. Recheck after retrieval and before consumption. A local BootLatch alone cannot supply external freshness. |
| Consume once | Provider lines 111–148 require an exact live reserved ticket, transition to consumed and increment the attempt count. The worker marks consumption uncertain before sending. A lost reply cannot silently undo it. Provider startup fences outstanding reservations. The local active identity is published only after a valid response. |
| Check current use | Worker lines 141–165 bind pipe nonce and sequence. Ordinary current observations can reuse at most 250 ms of monotonic cache time within provider expiry. Forced checks bypass that cache. `hosted_boot.rs:40–44,68–74` obtains a forced observation and consumes its time binding for execution. The model has bounded freshness. These checks do not prove instantaneous remote revocation. |

**Trusted translation.** The Rust adapter builds local validity verdicts
from the selected worker response. The local `ReservedRecord` reflects
the external reservation. Neither Rust's local realm number nor the
storage artifact ID can replace the full installation, credential and
attempt. The trusted worker and provider must remain in the threat model
for any equivalent native implementation.

### From selected images to local capabilities

- **Bootstrap.** `restart.rs:203–223` binds the current boot and service
  to a download session. `restart/pump.rs:11–51` checks charged custody,
  selected bootstrap and live authority, opens a private execution realm
  and checks again before the first child instruction or packet.
  `hosted_boot/transport.rs` provides a host loopback service with a
  current-boot check. This is hosted execution.
- **Transport.** `hosted_boot.rs:87` explicitly provisions
  `DeveloperInputAuthority` and `DeveloperFrameAuthority`. These are
  host adapter permissions for input and frame transport. The stored
  application functions at `dev_runner.rs:644–663` accept an admission
  callback and do not manufacture `DeveloperExecutionAuthority`.
  The frame driver has its own boot boundary in
  `os/compiler_retry/service/frame_port.rs:49–80`. Its copy actor gets
  buffer RW and length WRITE. The driver gets length READ, a NIC RX/TX
  handle and a buffer capability. A future guest driver must receive
  equivalent bounded rights through an authorized path.
- **Target.** `launch.rs:99–199` binds the original read verifier to the
  execution lane. It charges private storage and checks revision and
  launch serial. The callback rechecks read evidence, dependencies,
  image, custody and time after provider work.
  `launch/authority.rs:35–55` checks subject, issuer, epoch, purpose,
  artifact and generation, owner, boot and challenge. Only success commits
  revision, challenge and active identity. An attempted serial may already
  have advanced when execution is refused. No new boot attempt is
  implicitly granted or refunded by this callback.
- **Developer path.** `dev_shell.rs:253–358` checks ingress and registers
  sealed bytes. `dev_monitor.rs:641–659` provisions execution authority
  for the explicit run command. `dev_runner.rs:34–57,200–214,393–408`
  checks the required token and artifact before constructing the run.
  The token constructor is callable by trusted host Rust. Its force
  depends on who controls that host API. It is neither a user credential
  nor an authenticated guest capability. Compiler admission separately
  requires execution authority in `os/compiler_retry/admission.rs:131`.

Both routes use the same underlying supervisor construction. The server
or identity provider does not send an Anka64 memory capability.

| Local step | Exact source and effect |
|---|---|
| Present | `dev_runner.rs:539–601` seals supervisor and control objects. BootInfo requests RX for the artifact code, READ for control and READ for literals when present. The full artifact mapping confers no additional rights. |
| Install | `os.rs:2136–2282` trusts its BootInfo producer. It validates geometry, grants and maps, creates a domain and calls Fabric grant. Grant failure destroys the new domain. This API takes no browser token or provider ticket. It cannot authenticate the origin of BootInfo by itself. |
| Derive | The supervisor requests ordinary SPAWN. `os.rs:3538–4035` checks parental authority, derives bounded child grants and stages the process through prepare_process. The child receives no host execution token. |
| Dispatch | `dev_runner.rs:759–818` calls `kernel.run(1,1)` until it finds the running child under the exact parent and expected mapping. `os.rs:2286` captures the process range before the parent creates the child. The child cannot run in that round. Admission happens before scheduling continues. Refusal tears down the private run. Unwind scrubs the private state before propagating. |

### Configuration and installation scope

The build command and ordinary boot have different responsibilities.
`hosted_boot/image.rs:34–44` explicitly provisions developer execution
and publication authority to compile the bootstrap and demonstration
target. `scripts/setup/boot_operator.py:89–101` stages a selection and
separately requests a grant with the provider administrator credential.
Installing files alone confers no authority. The ordinary boot path
uses the selected images and never needs to launch a Keycloak server.

There is also a configuration difference worth preserving in the audit.
The development runner at `dev_runner.rs:182–214` reads
`ANKA_APPLICATION_RUN_CONFIG` through `dev_runner/run_config.rs:59`.
HB117 at `hosted_boot.rs:88` passes `DevelopmentRunConfig::default()`
to both the download and the target. An environment override on the
developer route cannot demonstrate effective installed-boot limits.

| Profile at this snapshot | Quantum | Max rounds | Dispatch ceiling | Socket ceiling | Trace records |
|---|---:|---:|---:|---:|---:|
| Developer without override and HB117 defaults | 50,000 | 40,000 | 2,000,000,000 | 2,000,000 | 16,384 |
| SR110 focused stored-launch fixture | 2,000 | 32 | 2,000,000,000 | 2,000,000 | 16,384 |

Both use 16 KiB supervisor and child stacks by default. HB117 also uses
a 4 KiB download window, zero retries and retrieval limits of 2 MiB,
100 million work units and 120 seconds. These are hosted settings.
They do not establish FPGA resource minima. Review how the accepted
machine profile reaches the native kernel before relying on these values.

## Verification

Run the [audit](../scripts/audit-hi01-boot.py) and its
[order checks](../scripts/test_audit_hi01_boot.py) from anka-cranelift.

```sh
python3 -B scripts/test_audit_hi01_boot.py
python3 -B scripts/audit-hi01-boot.py --loopback
```

The audit checks the existing HI01 hashes, stages the current files in a
temporary directory and removes inherited Anka overrides. It runs the
unmodified Rust tests before adding trace points to the temporary copy.
The optional loopback tests create isolated credentials, TLS peers and
a provider database. No live login, real provider transaction, installed
boot, grant change or enrolled executable replacement is involved.

The [receipt](evidence/hi01/boot.json) lists the tests and observed order.
The setup suites exercise local login, holder interaction, publication,
machine mTLS, provider transitions, clock limits and revocation.
The Python tests model the Rust peer. The Rust stored-launch tests use
a local policy fixture. Results from those layers cannot be combined
into a claim of a fresh live installed boot.

**81 Rust tests and 82 Python tests passed.** The two release-only,
opt-in real CC2 download and restart workloads remained ignored. Four
local tests check the trace analyzer, including deliberately reordered
and missing events. The Rust baseline and the four instrumented test
reruns use the same pinned inputs. The reruns exercise six cases.

| Existing fixture | Child domain and initial PC | First child fetch observed |
|---|---|---|
| P93h3 developer run | 1, 0 | Yes, exit 42 |
| SR110 permitted stored application | 2, 20496 (0x5010) | Yes, after revision 1 committed, exit 42 |
| SR110 default denial | 2, 20496 | No request |
| SR110 revocation during execution approval | 2, 20496 | No request |
| SR110 stale clock at commit | 2, 20496 | No request |
| SR110 policy unwind | 2, 20496 | No request |

Supervisor domain 0 and child domains 1 and 2 are observations in private
test machines. They carry no external meaning. The trace marks preparation
immediately before spawn, target lookup before the admission callback,
the successful policy commit, the callback result and the first Fabric
fetch request and decoded word per domain. In the unwind case no callback
result returns. Each failing SR110 test also checks retained charge and
launch revision. These are serialized hosted tests. They cannot establish
the same exclusion under native preemption or multiple CPUs.

## What HI01 still needs to resolve

1. **Authority at reset.** The current host supplies trusted code, runtime
   selection, private credential access, clocks, freshness observations
   and the producer of BootInfo. A native boot needs an explicit account
   of which firmware, machine resources and guest components supply each
   dependency. Identify the minimum authority to reach the provider
   before permitting general application execution. Include network
   failure, no trustworthy time, revocation and uncertain consumption.
2. **First dispatch under preemption.** A running process with RX grants
   exists before the final policy check. The current ordering relies on
   a private realm and a serialized scheduler. Determine where the
   equivalent exclusion is enforced when interrupts, another CPU or
   device work can run. Check interruption after derivation, immediately
   before commit, immediately after commit and before the first fetch.
   A rejected incarnation must never execute, even after slot reuse.
3. **Identity handoff.** Bind operator selection, exact boot incarnation,
   stored artifact, launch owner, process generation and event authority
   without collapsing them into one number. Trace how a subsequent
   terminal login obtains its own session and delegation. Neither the
   developer token nor the installed machine credential should be
   forwarded to an application.

Relevant upstream Kleis predecessors include
`anka110_keycloak_adapter.kleis` and `anka110_installation_enrollment.kleis`
for trusted identity and enrollment, `anka110_boot_identity.kleis` and
`anka110_hosted_boot.kleis` for boot binding and consumption,
`anka110_stored_restart.kleis` and `anka110_stored_launch.kleis` for
freshness and launch, and `anka93h3_execution_authority.kleis` for
development presentation. They depend on modeled trust and bounded
assumptions. This audit adds no proof or accepted privileged interface.
HI01 remains open. K4L.3c stays in HI05.

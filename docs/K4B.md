# K4B · Who can complete a blocked protected syscall?

**[Acceptance level 5](../mcpur2/os-boot-plan.md#native-binary-acceptance) for one ordered NE147 endpoint and two pre-admitted processes.**
The same linked supervisor and protected user bytes ran on MCPUR, MCPUR2
and standalone QEMU. The 31 runs covered 40,705 instruction fetches,
273 timer interrupts and 19 actual waits. Both jobs recovered their own
locals and exited with 41 and 42.

## Where the original authority comes from

Anka's tests exercise several different entry points. The references below
are relative to the existing ~/git/cee/anka tree at e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13
including local changes. [The rebuild check](../scripts/check-k4b.py)
pins the relevant OS and native-event source contents.

| Entry point | Who provisions authority and what it permits |
| --- | --- |
| Installed system | External Keycloak authenticates the person during enrollment. Local approval, machine binding, provider publication and confirmation also matter. HB117 uses the enrolled machine credential and a fresh consumed attempt for the selected image. Ordinary restart needs no interactive login. A user session is a separate decision. See [installed boot](../mcpur2/os-boot-plan.md#boot-authority--required-for-an-installed-system). |
| Development monitor | The explicit command provisions short-lived host permissions in src/anka64/dev_monitor.rs. DeveloperIngressAuthority in dev_shell.rs admits bytes in development mode. Placement, sealing and exact-generation registration do not grant the guest execution permission. Sealed mode rejects developer ingress. |
| Development runner | DeveloperExecutionAuthority in src/anka64/dev_runner.rs permits presentation of the registered artifact for normal spawn. Input including empty input requires DeveloperInputAuthority. Socket and frame injection have their own permissions. These Rust tokens stay on the host. The hosted boot adapter in hosted_boot.rs also supplies input and frame permissions after bootstrap admission. Neither authorizes an installed launch by itself. |
| Protected NE147 test | In src/anka64/os/native_events/tests.rs the trusted fixture calls create_process (os.rs), which allocates objects, creates a domain and grants RW data and stack. seal_code_object (guest_compiler.rs) seals text before granting RX. The test admits a validated pointer program. The receiver creates an endpoint and delegates POST to a particular sender. |
| K4B | The trusted board setup supplies sealed code, scoped stacks and two fixed identities. MCPUR uses boot_linked and Kernel::boot with no additional BootGrant entries, plus explicit supervisor mappings. MCPUR2 and QEMU start with protected banks already admitted. The guest supervisor initializes the two grant records. No login, installed boot decision or developer token exchange is being tested here. |

An authority check is still necessary after launch. An authorized process
can lose RECEIVE while it sleeps. Knowing a grant number, having permission
to POST, or running on the same CPU cannot authorize another process's reply.

In a temporary copy of Anka, 24 tests passed with the following filters.

```sh
cargo test --locked --offline --lib -- p93h1_ p93h3_ p108_input_bridge \
  ne147_real_guest_trap ne147_protected_pointer_kind tc123_nonzero_callable_entry
```

These include missing permission, stale generation and placement failures.
They are a focused sample of the source tree. They do not exercise live Keycloak.

## Guest behavior and hardware boundary

The [projection](../scripts/k4b/project.py) takes the scheduler predicate,
syscall numbers and event error values from Anka. It specializes the WAIT
and POST logic by hand for one ordered endpoint, receive grant 2 and
delegated POST grant 3. The [reference adapter](../scripts/k4b/oracle.rs)
runs the receiver through the original Anka dispatcher separately, creates
and delegates the actual grants and compares blocking and all six result
words. The sender in this oracle uses the kernel POST API. Both jobs
execute TRAP in the linked two-bank run. The full Rust event registry,
dynamic grant creation and SM149 session relay are outside this port.

1. Each job calls the same protected leaf from a different CALL site.
   R6:R7 and R10:R11 carry live caller and callee pointers. At PC 64 the
   leaf traps with SYS_NATIVE_EVENT in R0 and scalar arguments in R1–R5.
2. The guest checks kinds, operation, role, grant and cursor. An empty
   blocking WAIT records the grant, cursor and event ticket. The scheduler
   skips that job. POST advances the cursor and rechecks the wait binding.
   A trusted test input can revoke RECEIVE between installation and POST.
   The reference kernel resolves the revocation immediately. The projection
   checks it during the producer trap, with no intervening guest execution.
3. The supervisor sees the kind flag, six arguments and private event
   identifier in page words 34–41. It stages status and value in 43–44,
   selects the bank in 45 and submits the ticket through 42. The hardware
   checks the bank, outstanding syscall, monotonic ticket and saved image
   before latching one reply. The ticket is local to this board lifetime.
4. ERET rechecks the parked state and installs only R0–R5 as scalars.
   R2–R5 become zero. Timer returns ignore staging even when the guest
   writes 99 there. After returning at PC 68, the job reads its leaf local,
   returns through its original target, reads its caller local and exits.

| Input | WAIT outcome | Blocked |
| --- | --- | --- |
| Empty endpoint then POST, periods 0 through 16 | Success, cursor 1 | Yes |
| POST first | Success, cursor 1 | No |
| Nonblocking empty | WouldBlock (6) | No |
| Future cursor or unknown grant | Stale (4) | No |
| Sender's POST grant or invalid block flag | Denied (1) | No |
| RECEIVE revoked during wait | Stale (4) | Yes |

Boundary cases ran at periods 0 and 1. [MCPUR2 tests](../mcpur2/src/boot/entry/protected/linked/switch.rs)
also reject wrong tickets, replay, second submission, timer completion,
early return, revoked storage and counter exhaustion. Standalone QEMU rejects
three temporary supervisor mutations targeting the other live bank, submitting
twice and omitting submission. The successful runs use unchanged images.

## Reproduction

The [guest Rust](evidence/k4b/guest.rs) goes through rustc_codegen_cranelift
and the restricted scalar lowering. The user modules are assembled fixtures.
Anka parses all three AOMs and ankald links entry 0 in each image.
The supervisor occupies 2,304 bytes at 0x4000. User code occupies 80 bytes
at zero. The linker resolves CALL offsets 20 and 28 to 52.
See [digests](K4B.sha256), [disassembly](evidence/k4b/user.asm)
and [MCPUR traces](evidence/k4b/reference.tsv).

```sh
python3 -B scripts/check-k4b.py
shasum -a 256 -c docs/K4B.sha256
cargo test --manifest-path mcpur2/Cargo.toml --locked --offline --all-targets
python3 -B mcpur2/check-cpu.py
(cd ../anka-qemu && bash qemu/standalone.sh)
```

The next authority boundary is replacing pre-admission with explicit
launch and delegation, including missing grants, stale process generations
and teardown while blocked. Preserve a separate installed boot path.

# HI02 · Delayed resume after execution authority withdrawal

**Retiring A prevents its old control grant from resuming replacement C.**
Withdrawing only A's execute grant lets the hosted event return restore A's
registers and PC. Fabric then denies the next fetch. Regranting execute
permission in A's still-live domain lets that same saved context finish.

For a permanent stop, use the existing process lifecycle and retire the
old identity. Give C a new process generation when recycling A's slot,
a fresh domain, distinct execution and control grants, and its own saved
state. B can continue using the original sealed object throughout.

## Three orderings

The [probe](../scripts/audit-hi02-resume.py) uses the
[shared executable experiment](HI02-shared-exec.md) in a temporary build
of Anka at `71c7841` with local changes. The [receipt](evidence/hi02/resume.json)
records input hashes and results. The parent seals one image and spawns A
and B. A executes one instruction, setting R1 to 42. A timer interrupt
saves its protected register image with return PC 4. The handler writes
99 to R1 so a successful restore can be distinguished from the handler's
live state. NE147 Pause prevents A from progressing. The probe removes
A's exact RX grant and confirms there is no remaining execute coverage
at PC 4. B executes its first instruction while A is suspended.

| Ordering after withdrawal | A | B | C |
|---|---|---|---|
| Spawn C in slot 3, resume A in slot 1 | R1 and PC restored. Fetch at 4 faults with NoCapability | Exit 42 | Exit 42 |
| Spawn C in slot 3, separately regrant RX to A, resume A | Original saved context exits 42 | Exit 42 | Exit 42 |
| ForceEnd A, reclaim it and spawn C in slot 1 | Resume denied before reclamation and after reuse | Exit 42 | Exit 42 |

In the third case, C had A's slot with generation incremented by one.
The old domain was gone. The test interrupted and paused C with its own
control grant before delivering A's stale Resume and ForceEnd requests.
Both failed. A new control grant targeting A's old key also failed.
C remained unschedulable with one saved event and R1 still 99. C's own
grant permitted resume and restored 42. Delayed removal of A's old RX
ID failed against both domains. The shared code generation never changed.

## What each layer guarantees

Anka paths below are relative to `src/anka64`.

* `os/native_events.rs::native_control` checks the caller, control rights
  and live target ProcessKey. Resume clears a pause flag. Execution
  authority is a separate check. ForceEnd calls `finish_process` and
  death invalidates control relationships.
* `os.rs::validate_process_key` accepts a generation-current zombie for
  WAIT. The live control path requires a running process. Reclamation
  waits for `native_reap_ready`, retires resources, destroys the owned
  domain and increments the generation or retires the slot on overflow.
  The test calls reclamation directly after ForceEnd with no outstanding
  service work. A real lifecycle must honor custody and wait obligations.
* `os.rs::handle_async_interrupt` reaches `resume_from_trap`, which calls
  `core.rs::event_return`. That primitive checks the saved context,
  domain and header. It has no Fabric argument. Its caller supplies a
  slot, so asynchronous requests must validate the exact incarnation
  before entering that synchronous path. A slot alone cannot identify A.
* Fabric checks the current domain's executable coverage on fetch. A
  new independent grant in A's domain can cover A's old PC. In contrast,
  authorizing C in a different domain never restored A's execution rights.

Anka's `theories/anka110_native_event_control.kleis` examples 008 and
011–015 already cover force, incarnation isolation and pause/resume
semantics. The experiment combines those concerns with executable
withdrawal and protected event restoration. It adds no formal proof.

## Implications for native execution

MCPUR2 already checks the destination again at publication in
[scalar ERET](../mcpur2/src/boot/entry/eret.rs). Its
[protected switch](../mcpur2/src/boot/entry/protected/linked/switch.rs)
checks the saved owner, CPU, activation state and code/stack generations.
A selective grant withdrawal can leave both object generations unchanged.
For HI03, specify how activation validates the live process incarnation
and current execution authority at the same boundary as publishing
the saved image. If A was retired, a grant for C must never make A's
old saved image eligible. If the goal is to prohibit even restoration
after RX withdrawal, the hosted event return alone does not establish it.

The probe deliberately separates timer delivery from the synchronous
handler in `run_process_with_exit_stop` to insert controlled events. It
uses the real NE147 methods and timer return, with a test-only tagged
spawn variant and protected register saving enabled explicitly. It does
not demonstrate that the hosted scheduler naturally interleaves there.
It tests one saved timer image, without outstanding DMA, nested protected
calls or concurrent CPUs. The follow-up below adds one live call.

## Protected CALL across slot reuse

The [extended run](evidence/hi02/resume-frames.json) uses a second
shared image with two CALL sites and a version 7 manifest. The parent
places the image at the end of the sealed object so the loader receives
the exact metadata extent. Ordinary frame admission creates the protected
state. The test uses the same experimental tagged RX derivation as above.

A stops at PC 40 with two active frames, one writable local in R4:R5
and a return to PC 8. The timer moves the frames and return stack into
the saved image. With RX withdrawn the local still resolves. B exits 42.
After ForceEnd and reclamation the old scope no longer resolves even
under A's original domain ID.

C starts in slot 1 with an empty return stack and no local tag. C runs
through the first call and pauses in the second at the same PC 40.
The old control grant cannot resume C. C's own resume restores its own
pointer and a return to PC 12. PREAD reads 42, PUNFRAME retires C's
local, and RET reaches 12 with an empty return stack. C exits 42.
The code generation stays fixed. This checks the hosted lifecycle with
the test inserting a pause before synchronous timer handling.

See the [Anka64 compilation check](HI02-anka64-std.md) for the native boundary.

## Reproduce

Run from anka-cranelift with the existing sibling Anka files.

```sh
python3 -B scripts/audit-hi02-resume.py
python3 -B scripts/audit-hi02-shared-exec.py
cargo test --locked --offline --manifest-path mcpur2/Cargo.toml
```

Seven tests passed in the extended suspension run, including the three-case probe and saved CALL.
The earlier nine-test shared-executable run used the same input hashes and
reproduced all eight prior traces despite changes to Anka's source and
scripts since the earlier receipt. That earlier run also passed 161 MCPUR2 tests.
The three-process experiment ran on hosted Anka only. It remains to be
demonstrated on MCPUR2, standalone QEMU and FPGA.

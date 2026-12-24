# HI02 · Indirect kernel interactions

Compiler retirement depends on two effects that a list of CPU and Fabric
method calls misses. The hosted kernel replaces an entire core and removes
an agent through a Rust map. A native kernel needs a way to request and
observe completion of those effects before reusing a stack.

This extends the [HI02 classification](HI02.md). Paths below are relative
to the existing Anka working tree under `src/anka64`. The findings are
interface requirements for review in Anka. No command encoding is implied.

## Retirement and rollback

In `os/compiler_retry/admission.rs:161–189` distinguish three outcomes.

1. Failed admission removes the agent and destroys its domain. No process
   key is published by that branch.
2. Retirement checks slot generation, exit, heap owner release and
   provenance quiescence. After reclaiming the process the kernel replaces
   its core at line 180, clearing saved register, event and frame copies.
   It clears the capability table, removes the agent, destroys the domain
   and stack object, and clears the slot's object before provisioning again.
3. If replacement allocation, placement or zeroing fails, the old stack
   stays unavailable. Refunding a reservation alone cannot establish reuse.

The native kernel owns process eligibility, cleanup policy and quarantine.
CPU and Fabric must preserve the identity being retired, prevent reuse of
stale protected state and establish when backing can safely be reused.
A Rust assignment supplies no evidence of draining physical transactions.
The [reset-domain investigation](HI01-reset-domains.md) applies if
retirement is interrupted. An interrupted retirement must either resume
against the same identity or leave the resource quarantined.

Four [mutable borrows](evidence/hi02/borrows.tsv) reach agent removal
through `BTreeMap::remove`. The other two are cleanup worker rollback and
teardown in `os/heap_application.rs:91,450`. Review revocation across both
paths. Removing a lookup entry alone says nothing about in-flight users.

The other two [whole-field assignments](evidence/hi02/replacements.tsv)
replace the temporary realm's Fabric in
`os/compiler_retry/publication/consumer/published/storage/launch.rs:142`
and `storage/restart/pump.rs:42` under the same directory tree. These are
hosted provisioning steps. They give no basis for allowing a guest to
replace physical Fabric or discard another domain's state.

## Publication, stored launch and authority

* `os/compiler_retry/admission.rs:90` reaches
  `guest_compiler.rs::install_trap_handler`, which writes a HALT through
  `Fabric::write_physical`. Preserve bounded image preparation and sealing.
  Arbitrary physical writes would exceed the installation requirement.
* `os/compiler_retry/publication.rs:62` compares structure, source, run,
  locale and stdio policy fields directly. This is an example of a helper
  with no matched machine method that still depends on Fabric state.
  A native implementation needs a consistent view of the selected policy.
* In the storage directory above, `launch.rs:99–110` requires guest origin
  and pointer equality with the retained verifier lane. Both function
  pointer calls at 164 and 175 use the same read-then-download check.
  The separate lane path locks its retained verifier and performs the
  same checks. Between checks, policy validates the image, samples time,
  obtains execute evidence and validates the image again. A fresh clock
  sample, budget check and custody recheck follow the second read check.
* `storage/restart.rs:85–105` shows why verification can change state.
  For a new binding the verifier advances the connection high-water mark
  and stores the binding and request **before** consulting the read
  provider. Failure can consume replay protection. Resource rollback
  must preserve that history. Repeating the exact bound request still
  requires current evidence.
* `dev_runner.rs:647–671` also passes a dynamic admission closure.
  Its trait dispatch falls outside the two function pointer sites.
  Keep provider decisions in trusted software. CPU and Fabric must
  enforce the admitted image, context and live authority at activation.
  The hosted checks leave a question for HI03. If revocation wins between
  the last software check and first fetch, what prevents any instruction
  from retiring under the old grant?

## Coverage and remaining uncertainty

The [helper table](evidence/hi02/helpers.tsv) groups 1,015 OS observations
by kind and target. Each cell gives target count / source observation count.
The first column includes helpers that also call further helpers.

| HI01 kind | Direct machine call | Only through further helpers | No matched machine call |
|---|---:|---:|---:|
| Kernel and device routes | 145 / 588 | 48 / 99 | 79 / 271 |
| Machine values passed | 10 / 22 | 8 / 11 | 7 / 24 |

The [analyzer](../scripts/audit-hi02-indirect.py) uses default-feature Rust
MIR with spans. It resolves exact function names or unique receiver and
method names inferred from impl declarations, follows cycles once and
stops at the selected machine types. The first span identifies a statement
in the body. These are possible syntactic paths. Name matching can merge
unrelated implementations or miss generics, trait calls, closures and
unwinding. An empty method set warrants inspection.

The 560 borrow rows report move/copy mentions grouped by caller and span.
They can combine temporaries. They establish neither alias lifetimes nor
writes. Five rows have only `no move/copy`. In `os.rs:931` a reference
escapes, and the block controller matches at 4182, 4791 and 4875 reach
submit at 4185, 4796 and 4879. In `os/preprocessor_transport.rs:29` an
alias reserves host vector capacity for return and event state. Hardware
capacity limits need separate treatment. The replacement scan covers
typed OS fields of the five types listed in the script.

Next inspect the remaining field reads, escaping aliases, error unwinding
and feature-specific dispatch against activation and retirement. Reconcile
the direct classification and related non-OS sites with current Anka before
HI03. This analysis provides no native boot or preemption acceptance.

## Reproduction

Anka was at `71c7841` with working changes. The [input hashes](evidence/hi02/indirect-inputs.json)
include ongoing TC156 work. Apply the [inventory delta](evidence/hi02/indirect.diff)
to a copy of [HI01 sites](evidence/hi01/sites.tsv) to interpret current
line IDs, counting the header as line one. The join test does this in a
temporary directory. The OS delta is in `os/structures.rs`. Lines 28–33
add protected bit-field access and scalar result publication.
`core/structures.rs::checked_bit_field` checks width, narrowing, alignment,
union state and read access, adding write checks for updates before
Fabric access. Track this path when refreshing HI02's direct index.

Run from anka-cranelift with the sibling Anka working files present.
The audit stages inputs in a temporary directory and compares generated
evidence. Use `--record` only when intentionally refreshing the snapshot.

```sh
python3 -B scripts/audit-hi02-indirect.py
python3 -B scripts/test_audit_hi02_indirect.py
python3 -B -c 'import runpy; runpy.run_path("scripts/audit-hi01-initial-authority.py")["run"]([],["sr110_live_kernel_", "c2_admission_", "tc156_masked_access_", "tc156_denials_"])'
```

The [17 passing Anka tests](evidence/hi02/indirect-tests.json) cover
hosted stored launch, compiler admission and retirement, and two TC156
access tests on the same inputs. They do not exercise a native hardware
retirement interface.

The [first-fetch investigation](HI02-first-fetch.md) tests withdrawal after
admission and before launcher or application fetch.

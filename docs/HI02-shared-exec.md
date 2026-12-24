# HI02 · Withdrawing execution authority on shared code

**Fabric can withdraw one child's execute grant while another child keeps
running the same sealed image.** The child needs its own domain and an
identifiable grant. The default spawn path provides the domain but leaves
the code grant untagged. Installing a second, tagged grant alongside the
original leaves a path to execute after the tagged grant is removed.

This follows the [first-fetch investigation](HI02-first-fetch.md). That
experiment used object revocation. Here two processes share one object,
so changing its generation would invalidate both.

## What Anka already implements

Source references are under `src/anka64` in Anka at `71c7841` with working
changes. See the [input hashes and outcomes](evidence/hi02/shared-exec.json).

* `os.rs:3333,3412–3444,3986–3990` grants RX after sealing, finds a
  covering parent capability and derives code into a fresh child domain
  for ordinary and extended spawn. `fabric.rs:510–548,787–817` stores
  these entries with no AuthorityId. The compiler admission route in
  `os/compiler_retry/admission.rs` also uses plain grant.
* `fabric.rs:183–190,561–629,661–714` already provides checked ID
  allocation, tagged installation, exact-source derivation and removal
  by domain and ID. Removal drops the entire entry, including any read
  permission it carried. Fresh IDs matter because removal compares the
  supplied ID against live entries. Allocate monotonically and fail on
  exhaustion. Domain-local uniqueness alone cannot prevent stale reuse.
* `fabric.rs:1054–1110` finds a covering capability by value and authorizes
  a request if **any** valid entry covers its object, span and permission.
  The fetch carries no requirement to match the ID originally used for
  launch. Removing one grant is sufficient only when no alternative
  execute path remains for the affected range.
* `os.rs:4244–4279` already couples handle withdrawal to exact Fabric
  removal for CAP_DROP. An implicit spawn code grant lacks that handle.
  Keep the execution binding kernel-owned. SM149's `sm_revoke` in
  `os/native_events/session_authority.rs:413` changes a session registry
  record. That function does not remove a Fabric code grant.

## Experiment

The [probe](../scripts/audit-hi02-shared-exec.py) runs in a temporary
copy of the current working files. A parent executes SYS_SEAL once and
SYS_SPAWN twice using the existing P82 lifecycle fixture. Only the parent
runs until both children exist. The probe checks separate domains and the
same code object at offset zero, then schedules each child through the
existing kernel. For expected denials it first checks the fault directly
with core.step, verifies the PC stayed put, then lets the kernel retry
and handle the fault.

Case 0 uses the original grant and derive operations. Cases 1–7 opt into
a test-only substitution at seal and default spawn. The test carries the
one parent's allocated ID in thread-local storage and derives a fresh ID
for each child with Anka's existing Fabric methods. The harness assumes
successful allocation. That storage and the test's unwraps are unsuitable
for concurrent or fallible production launches. Extended spawn and the
compiler route were inspected only.

| Case | Action before dispatch unless specified | A | B |
|---|---|---|---|
| 0 | Add and remove a tagged copy of A's ordinary RX | Exit 42 | Exit 42 |
| 1 | Remove A's only RX | NoCapability at PC 0 | Exit 42 |
| 2 | Give A another matching RX before removing the first | Exit 42 | Exit 42 |
| 3 | Remove A's RX, regrant under a fresh ID, replay old removal | Exit 42 | Exit 42 |
| 4 | Remove the parent's RX after both derivations | Exit 42 | Exit 42 |
| 5 | Revoke the sealed object globally | StaleGeneration | StaleGeneration |
| 6 | Remove A's RX after one instruction | NoCapability at PC 4 | Exit 42 |
| 7 | Keep an independent read grant and remove A's RX | WrongPermission at PC 0 | Exit 42 |

Every denied fetch ended in ProtectionFault. Case 7 checked read
authorization for the first word without issuing a data load. Case 3
reused A's original context. The stale removal failed, yet the new
grant authorized the old context. This is a useful distinction between
regranting permission and retiring a process. A delayed removal is
covered here. Asynchronous acknowledgements remain untested.

## Contract to take forward

1. **At launch**, have the native kernel retain the exact source and
   derived IDs with boot, process slot and generation, domain, object
   generation, extent and policy provenance. Preserve the selected
   parent entry's identity during lookup. Do not recover it by matching
   equal capability values. Use the tagged path from the outset and
   undo partial installation before publishing the child.
2. **For a single grant withdrawal**, verify the current binding and
   remove only that domain's exact entry. Preserve independent grants.
   If read access must survive, provision separate read authority.
   Parent withdrawal does not cascade. A policy requiring descendant
   withdrawal must track and invalidate those bindings explicitly.
3. **For a process stop**, prevent dispatch and resume of that process
   generation, including saved contexts. Serialize against regrant and
   concurrent activation. Recheck overlapping execute ranges, launcher
   and alternative entry paths before acknowledging withdrawal. Retire
   outstanding work under independent cleanup authority. A replacement
   context needs its own admission. Preserve B's domain and shared image.
4. **For CPU and Fabric**, define when outstanding fetches and cached
   decisions can no longer retire instructions under withdrawn authority.
   The single-core test establishes the next-fetch behavior only. A
   shared domain would also need a way to distinguish its contexts
   or separate their domains before promising per-process withdrawal.

The existing Anka `theories/anka_userspace_driver.kleis` DROP-2 and DROP-3
cover exact removal and preservation of a different ID. Extend those
obligations in HI03 with effective execute coverage and context lifetime.
The next discriminating test is a suspended A with a saved return,
withdrawal, a fresh grant for replacement C and a delayed resume of A.
Require A to stay retired while B and C can execute. No new opcode or
change to Fabric's object-wide revoke follows from this experiment.

## Reproduce

Run `python3 -B scripts/audit-hi02-shared-exec.py` from anka-cranelift.
The offline release run passed nine tests, including one eight-case probe
and eight existing spawn, derivation, drop and sender-lifetime tests.
The probe exercises hosted Anka. It does not establish native kernel,
QEMU, FPGA, multicore or live provider behavior.

The [delayed-resume investigation](HI02-delayed-resume.md) tests the
suspended A, unaffected B and replacement C orderings.

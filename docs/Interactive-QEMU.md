# An interactive Anka64 system on QEMU

**Target behavior.** Start QEMU once, sign in to an Anka64 session, and
type commands at a guest prompt. Launch multiple independent applications
in that session. The shell should return to the prompt after an application
exits, faults or is refused. This is a system acceptance test still to build.

## From a keystroke to the next prompt

1. Boot the installed system image on the bridge-free machine. Firmware
   and the guest kernel establish trusted root domains and device access.
   Follow the [installed boot rules](../mcpur2/os-boot-plan.md#boot-authority--required-for-an-installed-system).
   Machine boot permission alone cannot log in a user. Keycloak is external.
2. Connect the host terminal to the emulated console device. Its guest
   driver receives bytes, wakes a blocked reader and sends output back.
   Guest terminal services own line input, echo and the foreground session.
   QEMU transports bytes and emulates hardware. It never interprets a command.
3. A persistent guest shell reads a line, parses it and resolves an
   installed program in the guest namespace. A name selects a candidate.
   Guest services check the user's authority to execute that exact image
   and delegate only the resources needed for this invocation.
4. Use the [launch contract](K4L-launch-audit.md) to create a process with
   its own domain, stack, trap state and protected entry. Check authority
   before the first user fetch. Pass an explicitly scoped terminal
   binding and any authorized file inputs. Keep the shell's other handles
   and credentials private.
5. The launch owner waits on its own lifecycle handle. While the program
   runs, the guest routes foreground input and output to it. On exit or
   fault the guest collects the result, retires the child's authority,
   restores terminal ownership and wakes the shell. On refusal there must
   be no unauthorized fetch and no abandoned terminal binding.

The current scalar launcher can issue SPAWN and WAIT. A protected shell
cannot issue those syscalls under the existing protected dispatcher.
For the first implementation, use a guest scalar launch supervisor that
retains the lifecycle handle. If a separate protected shell requests a
launch, define and verify how its session and request are authenticated
and how it receives the completion. Do not give the shell the developer
runner's host tokens or assume the restricted single-spawn application
realm can serve a persistent multi-command session.

## First end-to-end demonstration

Use the actual Anka userspace programs from the existing sibling tree.
Install a guest file named `note` containing exactly `Anka64` and one LF.
The following is a proposed test transcript. The shell displays status
on request and handles command errors. Only the external programs count
as process launches.

```text
anka> hello
anka> status
42
anka> cat note
Anka64
anka> wc note
1 7
anka> cat private
access denied
anka> missing
command not found
anka> hello
anka> status
42
```

* `userspace/bin/hello.c` returns 42 without printing. Trace a fresh child
  identity on each run, including a new generation if a slot is reused.
* `userspace/bin/cat.c` and `wc.c` use `userspace/include/anka/file_tools.h`.
  Under the current FT131 contract they consume one read-only snapshot.
  The guest must resolve the operand and supply READ and LOOKUP for that
  snapshot. Neither tool currently parses a command-line path. The second
  count from wc is bytes. See Anka's `docs/FILE_TOOLS_RUNTIME.md`.
* Deny access to `private` before launching cat. Check that the previous
  snapshot cannot be reused. Also revoke execution permission between
  selection and dispatch, inject a child fault, and close the session
  while a foreground read is blocked. A closed session must not deliver
  bytes to a subsequent user.

Record the boot identity, session, process keys, first fetches, terminal
ownership changes, WAIT results and cleanup. Repeat the same image on
MCPUR2 and QEMU. Automation may feed keystrokes and compare device
output and traces. It must not resolve paths, create children, supply
per-command binaries or synthesize application output on the host.

## Delivery order

The [console prototype](../mcpur2/shell.md) proves a small command loop.
[K4L.1](K4L.1-reference.md) establishes hosted launch behavior. The next
work is native domain creation, protected launch and collection, then
guest terminal, file and session integration. Make the interactive test
part of QEMU system acceptance before the later SH07 guest build loop.
Booting a different test image for each command cannot pass this test.

## System architecture decision

Anka64 targets a general-purpose multitasking OS. The single slot, fixed
entry, two exact extents and immutable image in [K4L.2](K4L.2-launch.md)
bound a hardware test. They impose no limits on the kernel ABI. Keep the
test as a regression. Use the existing Anka process and memory architecture
to design the general machine interface before implementing K4L.3.

* MCPUR2 models the CPU, hardware Fabric and devices. QEMU emulates the
  complete machine. FPGA logic implements the same hardware contract.
  Hardware checks authority and isolates execution state.
* The native kernel manages concurrent processes, preemption, blocking
  syscalls, IPC, executable admission, memory allocation, sharing,
  revocation and reclamation. Each process can require multiple code,
  data, stack and shared objects. Future relocation must preserve object
  identity and coordinate in-flight access.
* Guest services and applications supply sessions, files, networking,
  shells, compilers and tools. The long-term test is to run installed AOM
  programs such as grep and nano in one authenticated session while
  other work continues. The host supplies devices and observes execution.

Exercise a foreground program while a second process remains runnable.
Check isolation during timer switches, transfer the terminal back on
exit and confirm unrelated work survives a denied launch or child fault.
Repeat until process slots and memory have been recycled. Capacity comes
from the machine profile and kernel policy. Exhaustion must be observable
and recoverable without rebooting QEMU.

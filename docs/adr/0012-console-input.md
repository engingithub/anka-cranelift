# ADR 0012 · Supervisor receive port

Scoped to the deferred SH07 console prototype. Extends [ADR 0005](0005-console.md).
No new ISA encoding. The address and shell request numbers remain provisional.

## Decision

Reserve 0x9078 for a single aligned 64-bit LD in authenticated supervisor
service. It lies between the initialized-prefix register and the first
frozen output byte in [ADR 0010](0010-integrated-console.md). A single
operation both observes availability and consumes a byte, avoiding a gap
between polling and dequeue.

| Result | Meaning |
| --- | --- |
| 0–255 | Consume one byte, including zero and 255 |
| 256 | Pending. Return to the caller without consuming input |
| 257 | End of stream until cold reset |
| Transport error | Quarantine the issuing context with Failure::Input |

No reset or user read, store or misaligned access can consume data.
The CPU authenticates the event before polling. A successful LD consumes
the byte even if a subsequent ERET fails. A later fault cannot replay
an already retired device operation. End of stream is a transport event
on the development machine. A temporarily empty physical UART would
report pending.

The library takes a one-shot source per instruction through
`Machine::step_with_rx`. A normal `step` supplies pending. The CLI accepts
input only with `--rom --console --stdin`. Its synchronous stdin read
can block emulator progress. Instruction budgets count retired work and
provide no wall-clock timeout. Use nonblocking polling or a bounded input
queue before requiring other processes to advance during an interactive
wait. No host command parser, guest memory writes or implicit login.

## Guest policy

The shell ROM reserves TRAP 7 with R0 = 256 to request input. Values
0–255 request output. The guest handler reads the frozen argument, issues
the device operation and returns through ERET. It rejects other requests.
Pending returns to the shell for retry. This scalar ABI applies only to
this development ROM. A production kernel must authorize the caller's
session and stream before dequeue, preserve stream ownership across
switches and report errors through its process I/O ABI.

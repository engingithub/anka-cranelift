# ADR 0005 · Polled supervisor transmit console

Accepted for the MCPUR2 development board. No Anka ISA change.

Anka at 10fc2d4 implements SYS_WRITE through os.rs and byte_output.
That interface validates an entire buffer. A UART accepts individual
bytes. Future guest software owns validation and output policy. The
emulator supplies only a device. This interface is provisional until
Anka, QEMU and the FPGA board agree.

Launch, event and timer registers occupy 0x9000 through 0x903f
([ADR 0001](0001-first-user-entry.md), [0002](0002-supervisor-event-reads.md)
and [0003](0003-interrupt-delivery.md)). Reserve the next two aligned
64-bit supervisor MMIO words, outside user stack offsets 0x1000–0x1fff.

| Address | Operation | Effect |
| --- | --- | --- |
| 0x9040 | LD | Return 1 if at least one of four FIFO slots is free, otherwise 0. |
| 0x9048 | ST | Enqueue one value in 0..255. |

Only reset code and an authenticated supervisor service can use these
ports. Wrong direction, alignment, width, value, user access and writes
while full fail before enqueue. Reset rejects invalid firmware operations.
Invalid runtime accesses quarantine the issuing context. Polling code
must recheck readiness. No implicit retry, receive path or interrupt.

Cold reset discards queued bytes. Launch and ERET preserve the queue.
Offer at most the oldest byte after each retired instruction. Remove it
only on sink acceptance. A stalled sink leaves guest execution subject
to the ordinary instruction budget. The CLI drains to a discard sink for
trace-only runs. With --console it transports bytes on stdout and reports
diagnostics on stderr. The host supplies no banner, timer message or
login grant. The console is a development device, independent of enrollment.

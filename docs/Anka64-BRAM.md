# Anka64 fabric on FPGA block RAM

Design notes from the Gemini discussion, mapped to the sibling Anka
project's `docs/RTL_FUTURE_WORK.md` at `206376d`. Treat the suggested
Kria K26 geometry and block counts below as planning inputs. Verify the
exact part, port modes, ECC configuration and timing in the device guide
and synthesis reports before selecting a board.

## First experiment

Use a small, parameterized object table and payload RAM behind a serialized
fabric controller. Start with a synthetic requester. Compare architectural
completion events with the Rust reference while varying memory latency,
backpressure and revocation timing. Add authorized instruction fetch before
running a compiled AOM image. This follows increments 0–2 of the RTL plan.

| Candidate storage | Role to measure |
|---|---|
| Registers or LUTRAM | Pipeline state, hot entries, small queues |
| BRAM | Object metadata, generation checks, payload scratchpad, staged writes and bounded trace FIFO |
| UltraRAM | Deeper tables or larger payload banks where available |
| DDR | Bulk payloads, OS heap and compiler working sets once the on-chip budget is exceeded |

Keep the authority tables accessible only through controlled fabric
operations. Include instruction fetch, DMA, debug, boot, maintenance and
ARM host paths in the access review. A trace reader needs an explicit
visibility policy. Decide what happens when the trace queue fills.

## Resource arithmetic to carry into synthesis

For a hypothetical 16,384-entry table with 144 bits per entry, the data
alone occupies 2,359,296 bits, or **288 KiB**.

| Proposed physical shape | Width banks | Depth banks | Total blocks |
|---|---:|---:|---:|
| 512 × 72 bits per 36 Kib BRAM | 2 | 32 | **64** |
| 4,096 × 72 bits per 288 Kib UltraRAM | 2 | 4 | **8** |

The discussion's 32 BRAM estimate covers only half the proposed table.
Under its assumed inventory of 144 BRAM and 64 UltraRAM blocks, the raw
total would be 2,952 KiB. Reserving this table once leaves 2,664 KiB
before other costs. A four-to-eight-block BRAM trace FIFO would consume
another 18–36 KiB. Account separately for protection metadata, duplication,
ECC, banking waste, alignment, caches, stacks and transaction buffers.
Measure actual peak live data and code for the kernel, AnkaCC and rustc
separately before claiming any workload fits entirely on chip.

## Decisions still open

- **Layout.** Budget object identity, generation, bounds, placement, rights,
  ownership, lifecycle and transaction state separately. A 128-bit pointer
  payload does not contain all the authority metadata. Two 72-bit lanes
  only give 16 spare bits if all 144 bits are available to the design.
  Check whether ECC or the selected port mode consumes those bits.
- **Ports and latency.** Verify that the proposed width supports the
  required reads and writes. Do not assume two unrestricted read/write
  ports at maximum width. Specify same-entry collision behavior and
  arbitration between validation, revocation and commit. Measure the full
  request-to-response path, including clock crossings and pipeline stages.
- **Transactions.** Stage writes privately. Publish all banks at one
  defined commit point after revalidating the generation and permissions.
  A revocation ordered before commit must deny the request. A later
  revocation cannot undo a completed write. Check reset, buffer exhaustion
  and repeated clocks for partial or duplicate commits.
- **External memory.** Preserve the same authority checks, ordering and
  failure semantics through the DDR controller. Test delayed completions
  after revocation, context retirement and object reuse.

## Compiler regression cases for the fabric

Reuse the RS03.1 Rust fixtures once protected frames and calls are available.
Carry the expected fault or return value with each image.

1. Check a six-byte logical view inside a 32-byte allocation. Reject
   padding access, wrapping indices and a one-past dereference.
2. Copy an iterator through Enumerate and Take. The current backend uses
   48 bytes for either a 24-byte or 32-byte logical record with a separate
   aligned 16-byte tagged pointer cell. Check that ordinary scalar writes
   cannot forge or preserve an invalid tag.
3. Reborrow a writable pair through a raw pointer. Change one field and
   preserve both neighbors. Reject the equivalent shared-input mutation.
4. Exercise closure borrows, spill/reload, lifetime expiry and a stalled
   transaction racing revocation. Compare the result, metadata effects,
   fault class and commit count with Anka64Core.

Record table depths, queue sizes, bandwidth, worst-case latency, LUT and
memory use, maximum clock after routing and the first exhausted resource.
Keep capacity parameters independent of the protected ABI.

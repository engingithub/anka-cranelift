# Host Cranelift inventory for the native kernel audit

Anka `e9d008432fc0f5fd7fbae9ff9afd90c2074a0a13` (modified checkout), rustc `e7d44143a12a526488e4f0c0d7ea8e62a4fe9354`

- `Cargo.lock` SHA-256 `6171385fb20a07f3d005ce494c293662bb210d1ab9c1dc667e0fd76cadd973e6`
- `src/anka64/os.rs` SHA-256 `0e77a6d45b738581cf9d6619996571c4c3a5afb7200086cf4da100f5849ddad4`
- `src/anka64/os/application_run.rs` SHA-256 `3a915005a2bbc5d5feaa0736b1dd7fae2df5e704245b910ef3654b7a8c70c291`
- `src/anka64/core.rs` SHA-256 `6c7d02796870301f1582401671867c82792067db8658a03d0250474118e7e960`
- `src/anka64/hosted_boot.rs` SHA-256 `9c18228b28dfbef2838e73bfa5eec93544d660f86ddcd387b8046c2379c77805`

Host object format: Mach-O 64-bit object x86_64

Filename length diagnostics in the full dump: 9626

| Body in os.rs | Host signature | Blocks | Direct call sites |
|---|---|---:|---:|
| `boot` | `(i64, i64) -> i8 system_v` | 132 | 62 |
| `run` | `(i64, i64, i64) system_v` | 36 | 20 |
| `run_process_with_exit_stop` | `(i64, i64, i64, i8 uext) -> i8 uext system_v` | 106 | 68 |
| `handle_syscall` | `(i64, i64) system_v` | 153 | 151 |
| `handle_protected_buffer_write` | `(i64, i64, i64, i64) system_v` | 15 | 8 |
| `handle_protected_buffer_read` | `(i64, i64, i64, i64) system_v` | 7 | 5 |
| `resume_from_trap` | `(i64, i64) system_v` | 9 | 3 |
| `validate_process_key` | `(i64, i64) -> i64, i64 system_v` | 13 | 4 |
| `handle_wait` | `(i64, i64) system_v` | 44 | 35 |
| `wake_waiters` | `(i64) system_v` | 59 | 38 |
| `finish_process` | `(i64, i64, i64, i64) system_v` | 20 | 14 |
| `is_schedulable` | `(i64) -> i8 uext system_v` | 17 | 7 |
| `encode_wait_result` | `(i64) -> i64, i64 system_v` | 8 | 0 |
| `classify_halt` | `(i64) -> i64, i64 system_v` | 22 | 6 |
| `write closure` | `(i64 sret, i64) system_v` | 127 | 85 |

## C03 textual compatibility at Wasmtime `0807b003ef6250372b57cc083d2df28f8728abee`

| Body | Verified optimized blocks | Verified unoptimized blocks |
|---|---:|---|
| `boot` | 132 | 132 |
| `run` | 36 | 36 |
| `run_process_with_exit_stop` | 106 | 107 |
| `handle_syscall` | 153 | 153 |
| `handle_protected_buffer_write` | 15 | 15 |
| `handle_protected_buffer_read` | 7 | 7 |
| `resume_from_trap` | 9 | 9 |
| `validate_process_key` | 13 | 14 |
| `handle_wait` | 44 | 44 |
| `wake_waiters` | 59 | 59 |
| `finish_process` | 20 | 20 |
| `is_schedulable` | 17 | 17 |
| `encode_wait_result` | 8 | 9 |
| `classify_halt` | 22 | 23 |
| `write closure` | 127 | 127 |

Verified 15/15 optimized and 15/15 unoptimized bodies.

CLIF verification only. No Anka machine code was generated.

Selected .opt.clif bodies only. Counts are static and exclude indirect calls.
See the [audit](Native-kernel-audit.md) for scope and limitations.

# Host Cranelift inventory for the native kernel audit

Anka `65c193f338beb024b700e1e506df3974f1f301ca` (modified checkout), rustc `e7d44143a12a526488e4f0c0d7ea8e62a4fe9354`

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
| `handle_spawn` | `(i64, i64) system_v` | 31 | 18 |
| `create_child` | `(i64 sret, i64, i64) system_v` | 99 | 62 |
| `create_child_with_env` | `(i64 sret, i64, i64) system_v` | 508 | 329 |
| `prepare_process` | `(i64, i64, i64, i64, i64, i64) -> i64, i32 system_v` | 73 | 55 |
| `spawn` | `(i64, i64) -> i64, i32 system_v` | 30 | 43 |
| `install_lifecycle` | `(i64, i64, i64, i32) -> i64 system_v` | 20 | 11 |
| `resolve_lifecycle` | `(i64, i64, i64) -> i64, i64 system_v` | 22 | 10 |
| `reclaim_process` | `(i64, i64) system_v` | 44 | 37 |
| `terminate_orphans` | `(i64, i64, i32) system_v` | 31 | 22 |
| `alloc_stack_extent` | `(i64, i64) -> i64, i64 system_v` | 13 | 6 |
| `alloc_trap_extent` | `(i64, i64) -> i64, i64 system_v` | 13 | 6 |
| `is_schedulable` | `(i64) -> i8 uext system_v` | 17 | 7 |
| `encode_wait_result` | `(i64) -> i64, i64 system_v` | 8 | 0 |
| `classify_halt` | `(i64) -> i64, i64 system_v` | 22 | 6 |
| `write closure` | `(i64 sret, i64) system_v` | 127 | 85 |

## Launch dependencies and K4 scalar lowering gaps

| Kernel body | Outside scalar opcode families | Direct call targets (leaf names) |
|---|---|---|
| `handle_spawn` | br_table, call, imul, ireduce, symbol_value, trap, uextend | ?, as_u64, create_child, create_child_with_env, index, index_mut, install_lifecycle, resume_from_trap, write_syscall_result |
| `create_child` | br_table, call, imul, ireduce, select, symbol_value, trap, uextend | ?, as_ref, clone, create_domain, derive, destroy_domain, find_authorizing_cap, get, index, index_mut, is_none, map, prepare_process, resolve, resume_from_trap, unwrap, unwrap_or, write_syscall_result |
| `create_child_with_env` | band, br_table, call, imul, ireduce, select, symbol_value, trap, uextend, umulhi | ?, any, as_ref, checked_add, checked_mul, clone, create_domain, deref, derive, destroy_domain, drop_in_place, eq, find_authorizing_cap, from_bits_checked, from_le_bytes, get, index, index_mut, into_iter, is_none, iter, map, new, next, prepare_process, push, read_virtual_bytes, resolve, resolve_virtual_range, resume_from_trap, saturating_add, try_into, unwrap, unwrap_or, validate_no_map_overlap, write_syscall_result |
| `prepare_process` | br_table, call, ireduce, select, symbol_value, trap, uextend | ?, add, add_at, alloc_object, alloc_stack_extent, alloc_trap_extent, bind_heap_process, chunks_exact, deref, drop_in_place, finish_process, from_le_bytes, grant, halt, index_mut, initialize_object, into_iter, is_err, new, next, next_process_key, nop, place_object, push, seal_object, selected_application_startup, spawn, to_bytes, try_into, unwrap, words_mut, write_register |
| `spawn` | br_table, call, ireduce, symbol_value, trap | ?, bind_heap_process, checked_add, clear, deref, drop_in_place, expect, index, index_mut, iter, len, new, position, push |
| `install_lifecycle` | br_table, call, ireduce, select, symbol_value, trap, uextend | checked_add, deref_mut, enumerate, index_mut, into_iter, iter_mut, len, new, next, push |
| `resolve_lifecycle` | br_table, call, ireduce, select, trap, uextend | branch, deref, from_residual, get, slot, slot_generation |
| `reclaim_process` | br_table, call, ireduce, symbol_value, trap, uextend | ?, checked_add, clear, close_process_heap, destroy_domain, destroy_object, drop_in_place, index, index_mut, native_on_death, native_reap_ready, push, remove, retire_all_pointer_frames, take |
| `terminate_orphans` | br_table, call, ireduce, symbol_value, trap, uextend | close_process_heap, collect, deref, drop_in_place, enumerate, filter_map, index, index_mut, into_iter, iter, native_on_death, native_reap_ready, next, reclaim_process, remove, retire_all_pointer_frames, terminate_orphans |
| `alloc_stack_extent` | br_table, call, ireduce, symbol_value, trap | ?, deref, iter, position, swap_remove, zero_physical |
| `alloc_trap_extent` | br_table, call, ireduce, symbol_value, trap | ?, deref, iter, position, swap_remove, zero_physical |
| `handle_wait` | br_table, call, imul, ireduce, select, symbol_value, trap, uextend | ?, clone, encode_wait_invalid, encode_wait_result, eq, expect, from_u64, index, index_mut, native_reap_ready, reclaim_process, resolve_lifecycle, resume_from_trap, validate_process_key, write_syscall_result |
| `wake_waiters` | br_table, call, ireduce, select, symbol_value, trap, uextend | as_ref, clone, deref, drop_in_place, encode_exec_result, encode_wait_result, enumerate, eq, expect, index, index_mut, into_iter, iter, len, map, native_reap_ready, new, next, push, reclaim_process, resume_from_trap, take, unwrap, unwrap_or, write_syscall_result |
| `finish_process` | call, symbol_value | close_process_heap, drop_in_place, index, index_mut, native_on_death, ne, remove, retire_all_pointer_frames, terminate_orphans |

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
| `handle_spawn` | 31 | 31 |
| `create_child` | 99 | 100 |
| `create_child_with_env` | 508 | 508 |
| `prepare_process` | 73 | 73 |
| `spawn` | 30 | 31 |
| `install_lifecycle` | 20 | 20 |
| `resolve_lifecycle` | 22 | 22 |
| `reclaim_process` | 44 | 44 |
| `terminate_orphans` | 31 | 31 |
| `alloc_stack_extent` | 13 | 14 |
| `alloc_trap_extent` | 13 | 14 |
| `is_schedulable` | 17 | 17 |
| `encode_wait_result` | 8 | 9 |
| `classify_halt` | 22 | 23 |
| `write closure` | 127 | 127 |

Verified 26/26 optimized and 26/26 unoptimized bodies.

CLIF verification only. No Anka machine code was generated.

Selected .opt.clif bodies only. Counts are static and exclude indirect calls.
See the [audit](Native-kernel-audit.md) for scope and limitations.

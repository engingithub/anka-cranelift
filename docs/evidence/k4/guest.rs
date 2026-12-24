#![no_std]
pub const SYS_SPAWN: u64 = 7;
pub const SYS_WAIT: u64 = 8;
pub const SYS_YIELD: u64 = 2;
pub const SYS_SEND: u64 = 3;
pub const SYS_RECV: u64 = 4;
pub const SYS_EXIT: u64 = 0;
pub const SYS_MALLOC: u64 = 21;
pub const SYS_FREE: u64 = 22;
enum ProcessResult {
    Forced,
    Exited(u64),
    SupervisorFault,
    ProtectionFault,
}
#[inline(always)]
fn encode_wait_result(result: &ProcessResult) -> (u64, u64) {
    match result {
        ProcessResult::Forced => (3, 0),
        ProcessResult::Exited(code) => (0, *code),
        ProcessResult::SupervisorFault => (1, 0),
        ProcessResult::ProtectionFault => (2, 0),
    }
}
#[inline(always)]
unsafe fn get(p: *mut u64, i: usize) -> u64 {
    p.add(i).read_volatile()
}
#[inline(always)]
unsafe fn set(p: *mut u64, i: usize, v: u64) {
    p.add(i).write_volatile(v)
}

// Hardware slots are numbered 1 and 2. State 0 is vacant, 1 running,
// 2 exited, 3 reaped. Only the parent owns the single child handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p: *mut u64) -> u64 {
    let current = get(p, 0);
    if current == 0 {
        set(p, 16, 1);
        set(p, 6, get(p, 2));
        return 1;
    }
    if get(p, 1) == 0 {
        if current == 1 {
            let op = get(p, 8);
            if op == SYS_SPAWN {
                if get(p, 24) == 0 && get(p, 9) == 2 {
                    set(p, 24, 1);
                    set(p, 8, 0);
                } else {
                    set(p, 8, u64::MAX);
                }
            } else if op == SYS_YIELD {
                set(p, 8, 0);
            } else if op == SYS_WAIT {
                if get(p, 9) != 0 {
                    set(p, 8, u64::MAX);
                    set(p, 9, 0);
                } else if get(p, 24) == 1 {
                    set(p, 17, 2);
                } else if get(p, 24) == 2 {
                    set(p, 24, 3);
                    set(p, 8, 0);
                    set(p, 9, get(p, 32));
                } else {
                    set(p, 8, u64::MAX);
                    set(p, 9, 0);
                }
            } else if op == SYS_RECV {
                if get(p, 33) == 1 {
                    set(p, 33, 0);
                    set(p, 8, get(p, 34));
                    set(p, 9, 1);
                } else {
                    set(p, 8, 0);
                    set(p, 9, 0);
                }
            } else if op == SYS_MALLOC {
                if get(p, 4) == 0 && get(p, 9) == 8 {
                    set(p, 5, 0);
                    set(p, 4, 1);
                    set(p, 8, 24576);
                } else {
                    set(p, 8, u64::MAX);
                }
            } else if op == SYS_EXIT {
                if get(p, 4) == 1 {
                    set(p, 4, 0);
                    set(p, 5, 0);
                }
                set(p, 16, 2);
                set(p, 3, get(p, 9));
                set(p, 15, 1);
            } else {
                set(p, 8, u64::MAX);
            }
        } else {
            let op = get(p, 12);
            if op == SYS_MALLOC {
                if get(p, 4) == 0 && get(p, 13) == 8 {
                    set(p, 5, 0);
                    set(p, 4, 2);
                    set(p, 12, 24576);
                } else {
                    set(p, 12, u64::MAX);
                }
            } else if op == SYS_FREE {
                if get(p, 4) == 2 && get(p, 13) == 24576 {
                    set(p, 4, 0);
                    set(p, 5, 0);
                    set(p, 12, 0);
                } else {
                    set(p, 12, u64::MAX);
                }
            } else if op == SYS_SEND {
                if get(p, 13) == 1 && get(p, 16) == 1 && get(p, 33) == 0 {
                    set(p, 34, get(p, 14));
                    set(p, 33, 1);
                    set(p, 12, 0);
                } else {
                    set(p, 12, u64::MAX);
                }
            } else if op == SYS_YIELD {
                set(p, 12, 0);
            } else if op == SYS_EXIT {
                if get(p, 4) == 2 {
                    set(p, 4, 0);
                    set(p, 5, 0);
                }
                let (tag, detail) = encode_wait_result(&ProcessResult::Exited(get(p, 13)));
                set(p, 32, detail);
                if get(p, 17) == 2 {
                    set(p, 17, 0);
                    set(p, 24, 3);
                    set(p, 8, tag);
                    set(p, 9, detail);
                } else {
                    set(p, 24, 2);
                }
                set(p, 15, 2);
            } else {
                set(p, 12, u64::MAX);
            }
        }
    }
    if current == 1
        && (get(p, 24) == 1
            && get(p, 25) == 0
            && get(p, 26) == 0
            && get(p, 27) == 0
            && get(p, 28) == 0
            && get(p, 29) == 0
            && get(p, 31) == 0
            && get(p, 30) == 0)
    {
        return 2;
    }
    if (get(p, 16) == 1
        && get(p, 17) == 0
        && get(p, 18) == 0
        && get(p, 19) == 0
        && get(p, 20) == 0
        && get(p, 21) == 0
        && get(p, 23) == 0
        && get(p, 22) == 0)
    {
        return 1;
    }
    if (get(p, 24) == 1
        && get(p, 25) == 0
        && get(p, 26) == 0
        && get(p, 27) == 0
        && get(p, 28) == 0
        && get(p, 29) == 0
        && get(p, 31) == 0
        && get(p, 30) == 0)
    {
        return 2;
    }
    0
}

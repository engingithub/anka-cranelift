#![no_std]
pub const SYS_EXIT: u64 = 0;
pub const SYS_NATIVE_EVENT: u64 = 38;
#[repr(u64)]
pub enum Error {
    Denied = 1,
    Capacity = 2,
    Work = 3,
    Stale = 4,
    Empty = 5,
    WouldBlock = 6,
    Exhausted = 7,
    Policy = 8,
    Closed = 9,
    Busy = 10,
}
#[inline(always)]
unsafe fn get(p: *mut u64, i: usize) -> u64 {
    p.add(i).read_volatile()
}
#[inline(always)]
unsafe fn set(p: *mut u64, i: usize, v: u64) {
    p.add(i).write_volatile(v)
}

// One ordered endpoint with receive grant 2 and delegated POST grant 3.
// The hardware binds the completion doorbell to a single suspended event.
// The guest owns admission, blocking, grant rechecks and wakeup policy.
#[inline(always)]
unsafe fn answer(p: *mut u64, target: u64, ticket: u64, status: u64, value: u64) {
    set(p, 45, target);
    set(p, 43, status);
    set(p, 44, value);
    set(p, 42, ticket);
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p: *mut u64) -> u64 {
    let current = get(p, 0);
    if current == 0 {
        set(p, 16, 1);
        set(p, 24, 1);
        set(p, 6, get(p, 2));
        set(p, 48, 2);
        set(p, 49, 3);
        if get(p, 46) == 2 {
            return 2;
        }
        return 1;
    }
    if get(p, 1) == 0 {
        let op = get(p, 35);
        let ticket = get(p, 41);
        if op == SYS_EXIT {
            if current == 1 {
                set(p, 3, get(p, 36));
                set(p, 16, 2);
                set(p, 15, 1);
            } else {
                set(p, 32, get(p, 36));
                set(p, 24, 2);
                set(p, 15, 2);
            }
        } else if op == SYS_NATIVE_EVENT {
            let grant = get(p, 37);
            if get(p, 34) != 0 {
                answer(p, current, ticket, Error::Denied as u64, 0);
            } else if current == 1 && get(p, 36) == 4 {
                let observed = get(p, 38);
                let block = get(p, 39);
                let cursor = get(p, 33);
                if block > 1 {
                    answer(p, current, ticket, Error::Denied as u64, 0);
                } else if grant == get(p, 49) {
                    answer(p, current, ticket, Error::Denied as u64, 0);
                } else if grant != get(p, 48) {
                    answer(p, current, ticket, Error::Stale as u64, 0);
                } else if observed > cursor {
                    answer(p, current, ticket, Error::Stale as u64, 0);
                } else if cursor != 0 {
                    answer(p, current, ticket, 0, cursor);
                } else if block == 0 {
                    answer(p, current, ticket, Error::WouldBlock as u64, 0);
                } else {
                    set(p, 50, grant);
                    set(p, 51, observed);
                    set(p, 22, ticket);
                }
            } else if current == 2 && get(p, 36) == 1 && grant == get(p, 49) {
                // Trusted diagnostic revocation between installation and POST.
                // The producer cannot choose this input.
                if get(p, 47) == 1 {
                    set(p, 48, 0);
                }
                set(p, 52, get(p, 38));
                set(p, 33, 1);
                let wait = get(p, 22);
                if wait != 0 {
                    if get(p, 48) != get(p, 50) {
                        answer(p, 1, wait, Error::Stale as u64, 0);
                    } else if get(p, 33) > get(p, 51) {
                        answer(p, 1, wait, 0, get(p, 33));
                    } else {
                        return 0;
                    }
                    set(p, 22, 0);
                    set(p, 50, 0);
                    set(p, 51, 0);
                }
                answer(p, current, ticket, 0, 1);
            } else {
                answer(p, current, ticket, Error::Denied as u64, 0);
            }
        } else {
            return 0;
        }
    } else {
        set(p, 43, 99);
        set(p, 44, 99);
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

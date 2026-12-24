#![no_std]
pub const SYS_EXIT: u64 = 0;
#[inline(always)]
unsafe fn get(p: *mut u64, i: usize) -> u64 {
    p.add(i).read_volatile()
}
#[inline(always)]
unsafe fn set(p: *mut u64, i: usize, v: u64) {
    p.add(i).write_volatile(v)
}

// Two pre-admitted protected jobs. Only EXIT is needed. Timer entry
// cannot export a reply even when the supervisor modifies its scratch words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p: *mut u64) -> u64 {
    let current = get(p, 0);
    if current == 0 {
        set(p, 16, 1);
        set(p, 24, 1);
        set(p, 6, get(p, 2));
        return 1;
    }
    if get(p, 1) == 0 {
        if current == 1 {
            if get(p, 8) != SYS_EXIT {
                return 0;
            }
            set(p, 3, get(p, 9));
            set(p, 16, 2);
            set(p, 15, 1);
        } else {
            if get(p, 12) != SYS_EXIT {
                return 0;
            }
            set(p, 32, get(p, 13));
            set(p, 24, 2);
            set(p, 15, 2);
        }
    } else if current == 1 {
        set(p, 8, 99);
        set(p, 9, 99);
        set(p, 10, 99);
    } else {
        set(p, 12, 99);
        set(p, 13, 99);
        set(p, 14, 99);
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

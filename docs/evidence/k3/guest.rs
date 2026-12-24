#![no_std]
pub const SYS_WRITE: u64 = 1;
const MAX_WRITE: u64 = 0x10000;
pub(crate) const OUTPUT_BYTES: usize = 65536;
pub(crate) const IO_CHUNK: usize = 4096;
pub(crate) fn output_fits(used: usize, count: u64) -> bool {
    used <= OUTPUT_BYTES && count <= IO_CHUNK as u64 && count <= (OUTPUT_BYTES - used) as u64
}
const R0: u8 = 0;
struct Image {
    code_size: u64,
    entry: u64,
    code_offset: u64,
    lit_start: u64,
}
#[inline(always)]
unsafe fn get(p: *mut u64, i: usize) -> u64 {
    p.add(i).read_volatile()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn startup(p: *mut u64) -> u64 {
    let booted = get(p, 0) != 0;
    let sealed = get(p, 1) == 1;
    let img = Image {
        code_size: get(p, 2),
        entry: get(p, 3),
        code_offset: get(p, 4),
        lit_start: get(p, 6),
    };
    let obj_size = get(p, 5);
    let exists = get(p, 7) == 1;
    if booted {
        return 0;
    }
    if !exists {
        return 0;
    }
    if !sealed {
        return 0;
    }
    if img.code_size == 0 {
        return 0;
    }
    if img.entry >= img.code_size {
        return 0;
    }
    if img.code_offset > obj_size {
        return 0;
    }
    let image_size = obj_size - img.code_offset;
    if img.code_size > image_size {
        return 0;
    }
    if img.lit_start != 0 && (img.lit_start < img.code_size) {
        return 0;
    }
    if img.lit_start != 0 && (img.lit_start >= image_size) {
        return 0;
    }

    1
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vector(p: *mut u64) -> u64 {
    let words = [
        get(p, 0),
        get(p, 1),
        get(p, 2),
        get(p, 3),
        get(p, 4),
        get(p, 5),
    ];
    let kind0 = get(p, 6);
    let kind2 = get(p, 8);
    match words[R0 as usize] {
        SYS_WRITE => {}
        _ => return u64::MAX - 1,
    }
    let length = words[4];
    if words[1] != 0 || words[5] != 0 || kind0 != 0 || kind2 != 0 || length > MAX_WRITE {
        return u64::MAX;
    }
    if !output_fits(get(p, 9) as usize, length) {
        return u64::MAX;
    }
    if get(p, 7) != 1 || get(p, 10) != 1 {
        return u64::MAX;
    }

    if length > 0 {
        if get(p, 32) != 1 {
            return u64::MAX;
        }
        p.add(19).write_volatile(get(p, 11));
    }

    if length > 1 {
        if get(p, 33) != 1 {
            return u64::MAX;
        }
        p.add(20).write_volatile(get(p, 12));
    }

    if length > 2 {
        if get(p, 34) != 1 {
            return u64::MAX;
        }
        p.add(21).write_volatile(get(p, 13));
    }

    if length > 3 {
        if get(p, 35) != 1 {
            return u64::MAX;
        }
        p.add(22).write_volatile(get(p, 14));
    }

    if length > 4 {
        if get(p, 36) != 1 {
            return u64::MAX;
        }
        p.add(23).write_volatile(get(p, 15));
    }

    if length > 5 {
        if get(p, 37) != 1 {
            return u64::MAX;
        }
        p.add(24).write_volatile(get(p, 16));
    }

    if length > 6 {
        if get(p, 38) != 1 {
            return u64::MAX;
        }
        p.add(25).write_volatile(get(p, 17));
    }

    if length > 7 {
        if get(p, 39) != 1 {
            return u64::MAX;
        }
        p.add(26).write_volatile(get(p, 18));
    }

    if length > 8 || get(p, 40) != 1 {
        return u64::MAX;
    }
    p.add(27).write_volatile(length);
    length
}

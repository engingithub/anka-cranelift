#![no_std]
#[repr(C)]
pub struct Flags(pub bool, pub bool, pub bool);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn consume(x: Flags) -> u8 {
    (x.0 as u8) | ((x.1 as u8) << 1) | ((x.2 as u8) << 2)
}
#[unsafe(no_mangle)]
pub fn flags() -> u8 {
    const MASK: Flags = Flags(true, false, true);
    consume(MASK)
}

#[unsafe(no_mangle)]
pub fn word(a: &[u64; 4], i: usize) -> u64 {
    if i < 4 {
        unsafe { *a.as_ptr().add(i) }
    } else {
        0
    }
}
#[unsafe(no_mangle)]
pub fn replace(a: &mut [u64; 4], i: usize, v: u64) -> u64 {
    if i >= 4 {
        return 0;
    }
    unsafe {
        let p = a.as_mut_ptr().add(i);
        let x = *p;
        *p = v;
        x
    }
}
#[unsafe(no_mangle)]
pub unsafe fn unchecked(a: &mut [u64; 4], i: usize, v: u64) {
    unsafe {
        *a.as_mut_ptr().add(i) = v;
    }
}
#[unsafe(no_mangle)]
pub fn local(x: u64, i: usize) -> u64 {
    let a = [x, 2, 3, 4];
    if i < 4 {
        unsafe { *a.as_ptr().add(i) }
    } else {
        0
    }
}
#[unsafe(no_mangle)]
pub unsafe fn wide(a: &mut [u128; 2], i: usize) -> u64 {
    let p = unsafe { a.as_mut_ptr().add(i) };
    unsafe {
        *p = 0x112233445566778899aabbccddeeff00;
        (*p >> 64) as u64
    }
}

#[unsafe(no_mangle)]
pub fn checked(a: &mut [u64; 4], i: usize, v: u64) {
    a[i] = v
}

// With 24 logical bytes an access at offset 16 must fail before
// writing the first half, even when the allocation is larger.
#[unsafe(no_mangle)]
pub unsafe fn partial(a: &mut [u64; 3], i: usize) -> u64 {
    unsafe {
        *a.as_mut_ptr().cast::<u128>().add(i) = 0x112233445566778899aabbccddeeff00;
    }
    1
}

// Exercise the nested byte index and the constant second field of a row.
#[unsafe(no_mangle)]
pub unsafe fn nested(a: &[[u8; 16]; 2], row: usize, byte: usize) -> u64 {
    unsafe { *a.as_ptr().add(row).cast::<u8>().add(byte) as u64 }
}

#[unsafe(no_mangle)]
pub unsafe fn second(a: &[(u64, u64); 2], row: usize) -> u64 {
    unsafe { (*a.as_ptr().add(row)).1 }
}

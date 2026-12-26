#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
// Keep the pointer addition out of line, as in unoptimized core.
// Safety requires n to stay in the allocation or one past it.
pub unsafe fn advance(p: *mut u8, n: usize) -> *mut u8 {
    unsafe { p.add(n) }
}
#[unsafe(no_mangle)]
#[inline(never)]
// The pinned private split requires mid to be a UTF-8 boundary in s.
pub unsafe fn divide(s: &mut str, mid: usize) -> (&mut str, &mut str) {
    let len = s.len();
    let p = s.as_mut_ptr();
    unsafe {
        (
            core::str::from_utf8_unchecked_mut(core::slice::from_raw_parts_mut(p, mid)),
            core::str::from_utf8_unchecked_mut(core::slice::from_raw_parts_mut(
                advance(p, mid),
                len - mid,
            )),
        )
    }
}
#[unsafe(no_mangle)]
pub fn inspect(mid: usize) -> usize {
    let mut data = [65u8, 66, 67, 68];
    // Every index from zero through four is an ASCII boundary.
    let s = unsafe { core::str::from_utf8_unchecked_mut(&mut data) };
    let (x, y) = unsafe { divide(s, mid % 5) };
    let n = x.len();
    let m = y.len();
    if n > 0 {
        unsafe { *x.as_mut_ptr().add(n - 1) = 88 };
    }
    if m > 0 {
        unsafe { *y.as_mut_ptr() = 89 };
    }
    // Encode both lengths and all four bytes so neighboring writes are observable.
    n * 10_000_000_000
        + m * 100_000_000
        + (data[0] as usize) * 1_000_000
        + (data[1] as usize) * 10_000
        + (data[2] as usize) * 100
        + data[3] as usize
}

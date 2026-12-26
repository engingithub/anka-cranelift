#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn offset(p: *mut usize, n: usize) -> *mut usize {
    p.wrapping_byte_add(n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn source(p: *const usize, n: usize) -> *const usize {
    p.wrapping_byte_add(n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn to_byte(p: *mut usize) -> *mut u8 {
    p.cast()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn from_byte(p: *const usize) -> *const u8 {
    p.cast()
}
#[unsafe(no_mangle)]
pub unsafe fn step(dst: &mut [usize], src: &[usize], n: usize) -> u8 {
    let d = to_byte(offset(dst.as_mut_ptr(), n));
    let s = from_byte(source(src.as_ptr(), n));
    unsafe {
        *d = *s;
        *d
    }
}
#[unsafe(no_mangle)]
pub unsafe fn round(s: &mut [usize], delta: usize) -> u8 {
    let p = offset(s.as_mut_ptr(), delta);
    let q = offset(p, 5usize.wrapping_sub(delta));
    unsafe { *to_byte(q) }
}

// The guest's core calls wrapping_offset through a signed count.
#[inline(never)]
#[unsafe(no_mangle)]
pub fn signed(p: *mut u8, n: isize) -> *mut u8 {
    p.wrapping_offset(n)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn unsigned(p: *mut u8, n: usize) -> *mut u8 {
    signed(p, n as isize)
}
#[unsafe(no_mangle)]
pub unsafe fn forwarded(s: &mut [usize], delta: usize) -> u8 {
    let p = to_byte(s.as_mut_ptr());
    let q = unsigned(p, delta);
    unsafe { *unsigned(q, 5usize.wrapping_sub(delta)) }
}

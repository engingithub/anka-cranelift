#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe extern "C" fn strlen(s: *const i8) -> usize {
    unsafe { scan(s) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn scan(mut s: *const i8) -> usize {
    let mut n = 0;
    while unsafe { *s } != 0 {
        n += 1;
        s = s.wrapping_add(1);
    }
    n
}
#[unsafe(no_mangle)]
pub fn measured(x: i8, y: i8) -> usize {
    let b = [x, y, 0];
    unsafe { strlen(b.as_ptr()) }
}
// The caller must provide a terminator inside the logical byte view.
#[unsafe(no_mangle)]
pub unsafe fn bounded(s: &[i8]) -> usize {
    unsafe { strlen(s.as_ptr()) }
}

#![no_std]
type Pair = (u64, u64);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn update(x: &mut Pair) {
    x.1 = x.0.wrapping_add(5)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn through(x: *mut Pair) {
    unsafe { update(&mut *x) }
}
#[unsafe(no_mangle)]
pub fn pass(x: &mut Pair) {
    unsafe { through(x) }
}

#![no_std]
use core::mem::MaybeUninit;
type Item = MaybeUninit<(f64, f64)>;
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn element(s: &[Item], i: usize) -> &Item {
    unsafe { s.get_unchecked(i) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn identity(x: &Item) -> &Item {
    x
}
#[unsafe(no_mangle)]
pub unsafe fn relay(s: &[Item], i: usize) -> &Item {
    identity(unsafe { element(s, i) })
}

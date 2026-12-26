#![no_std]
use core::{
    iter::{Copied, Enumerate},
    slice::Iter,
};
type Items<'a> = Copied<Iter<'a, *const ()>>;
#[inline(never)]
#[unsafe(no_mangle)]
pub fn wrap(x: Items<'_>) -> Enumerate<Items<'_>> {
    x.enumerate()
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pass(x: Enumerate<Items<'_>>) -> Enumerate<Items<'_>> {
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn identity(x: Items<'_>) -> Items<'_> {
    x
}
#[unsafe(no_mangle)]
pub fn relay(x: Items<'_>) -> Enumerate<Items<'_>> {
    pass(wrap(identity(x)))
}
#[unsafe(no_mangle)]
pub unsafe fn read(x: Iter<'_, *const ()>, i: usize) -> *const () {
    unsafe { *x.as_slice().get_unchecked(i) }
}

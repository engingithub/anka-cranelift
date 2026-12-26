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

#[inline(never)]
#[unsafe(no_mangle)]
pub fn begin(x: &[*const ()]) -> Iter<'_, *const ()> {
    x.iter()
}
#[unsafe(no_mangle)]
pub unsafe fn from_slice(x: &[*const ()], i: usize) -> *const () {
    unsafe { read(begin(x), i) }
}

// Safety: the selected element must be in the slice.
#[unsafe(no_mangle)]
pub unsafe fn advance(x: &[*const ()], skip: usize) -> *const () {
    let mut it = begin(x);
    if skip != 0 {
        it.next();
    }
    unsafe { *it.next().unwrap_unchecked() }
}

// A mutable cursor over a shared table may inspect its remaining length.
// IterMut would additionally grant write access to the pointer cells.
#[unsafe(no_mangle)]
pub fn remaining(it: &mut Iter<'_, *const u8>) -> usize {
    it.len()
}

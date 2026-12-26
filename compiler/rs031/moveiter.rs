#![no_std]
use core::{iter::Enumerate, slice::IterMut};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn transfer(i: IterMut<'_, u32>) -> IterMut<'_, u32> {
    i
}
#[unsafe(no_mangle)]
pub unsafe fn put(i: IterMut<'_, u32>, j: usize) -> usize {
    let x = transfer(i).into_slice();
    unsafe {
        *x.as_mut_ptr().add(j) = 123;
    }
    x.len()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn count(i: IterMut<'_, u8>) -> Enumerate<IterMut<'_, u8>> {
    i.enumerate()
}
#[unsafe(no_mangle)]
pub fn relay(i: IterMut<'_, u8>) -> Enumerate<IterMut<'_, u8>> {
    count(i)
}

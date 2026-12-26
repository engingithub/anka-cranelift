#![no_std]
use core::{
    iter::{Copied, Enumerate},
    slice::Iter,
};
type E<'a> = Enumerate<Copied<Iter<'a, *const ()>>>;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn step(it: &mut E<'_>) -> Option<(usize, *const ())> {
    it.next()
}

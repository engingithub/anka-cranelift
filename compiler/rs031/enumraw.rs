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
#[unsafe(no_mangle)]
pub fn caller(x: &[*const ()], skip: usize) -> Option<(usize, *const ())> {
    let mut it = x.iter().copied().enumerate();
    if skip != 0 {
        let _ = step(&mut it);
    }
    step(&mut it)
}

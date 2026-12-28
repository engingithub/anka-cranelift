#![no_std]
use core::{fmt::Debug, slice::Iter};
#[unsafe(no_mangle)]
pub fn advance<'a>(it: &mut Iter<'a, &'a dyn Debug>) -> Option<&'a &'a dyn Debug> {
    it.next()
}

#[inline(never)]
fn twice<F: FnMut() -> u32>(mut f: F) -> u32 {
    f() * 10 + f()
}
#[unsafe(no_mangle)]
pub fn captured(other: &mut Iter<'_, u32>) -> u32 {
    twice(|| match other.next_back() {
        Some(x) => *x,
        None => 0,
    })
}

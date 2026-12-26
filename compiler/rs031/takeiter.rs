#![no_std]
use core::{
    iter::{Enumerate, Take},
    slice::Iter,
};
type Indexed<'a> = Enumerate<Iter<'a, u8>>;
type Limited<'a> = Take<Indexed<'a>>;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn limit(x: Indexed<'_>, n: usize) -> Limited<'_> {
    x.take(n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn again(x: Limited<'_>) -> Limited<'_> {
    x
}
#[unsafe(no_mangle)]
pub fn relay(x: Indexed<'_>, n: usize) -> Limited<'_> {
    again(limit(x, n))
}

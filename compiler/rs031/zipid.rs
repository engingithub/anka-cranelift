#![no_std]
use core::{
    iter::Zip,
    slice::{Iter, IterMut},
};
type Pair<'a> = Zip<IterMut<'a, u32>, Iter<'a, u32>>;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn again(i: Pair<'_>) -> Pair<'_> {
    i
}
#[unsafe(no_mangle)]
pub fn relay(i: Pair<'_>) -> Pair<'_> {
    again(i)
}

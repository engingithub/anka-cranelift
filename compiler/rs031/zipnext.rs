#![no_std]
use core::{
    iter::Zip,
    slice::{Iter, IterMut},
};
type Pair<'a> = Zip<IterMut<'a, u32>, Iter<'a, u32>>;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn advance<'a>(i: &mut Pair<'a>) -> Option<(&'a mut u32, &'a u32)> {
    i.next()
}
#[unsafe(no_mangle)]
pub fn apply(i: &mut Pair<'_>) -> u32 {
    if let Some((d, s)) = advance(i) {
        *d = *s;
        *d
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub fn mixed<'a>(i: &mut Zip<IterMut<'a, u16>, Iter<'a, u64>>) -> Option<(&'a mut u16, &'a u64)> {
    i.next()
}

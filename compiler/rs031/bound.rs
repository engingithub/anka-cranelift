#![no_std]
use core::ops::{Bound, RangeBounds, RangeInclusive};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn first(x: &RangeInclusive<i32>) -> Bound<&i32> {
    x.start_bound()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn last(x: &RangeInclusive<i32>) -> Bound<&i32> {
    x.end_bound()
}
#[unsafe(no_mangle)]
pub fn get() -> i32 {
    match last(&(0..=56)) {
        Bound::Included(n) => *n,
        Bound::Excluded(n) => n.wrapping_add(1),
        Bound::Unbounded => -1,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(x: &u32, tag: u8) -> Bound<&u32> {
    match tag {
        0 => Bound::Included(x),
        1 => Bound::Excluded(x),
        _ => Bound::Unbounded,
    }
}
#[unsafe(no_mangle)]
pub fn read(x: u32, tag: u8) -> u32 {
    match choose(&x, tag) {
        Bound::Included(n) => *n,
        Bound::Excluded(n) => n.wrapping_add(1),
        Bound::Unbounded => 99,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn check(_: *mut (), k: u64) -> u64 {
    k
}
#[unsafe(no_mangle)]
pub fn forward(x: *const [usize; 4], k: u64) -> u64 {
    check(x as *mut (), k)
}
#[unsafe(no_mangle)]
pub fn erased(k: u64) -> u64 {
    check(&k as *const u64 as *mut (), k)
}

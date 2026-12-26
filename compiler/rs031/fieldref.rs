#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn check(r: &core::ops::RangeInclusive<usize>) -> bool {
    r.is_empty()
}
#[unsafe(no_mangle)]
pub fn entry(a: usize, b: usize) -> bool {
    check(&(a..=b))
}

#![no_std]
#![feature(numfmt)]
use core::{num::fmt::Part, slice::Iter};
#[unsafe(no_mangle)]
pub fn sum_parts(iter: Iter<'_, Part<'_>>) -> usize {
    iter.map(|part| measure(part)).sum()
}
// Keep the fixture self-contained when core supplies metadata only.
#[inline(never)]
pub fn measure(p: &Part<'_>) -> usize {
    match *p {
        Part::Zero(n) => n,
        Part::Num(v) => {
            if v < 10 {
                1
            } else if v < 100 {
                2
            } else if v < 1000 {
                3
            } else if v < 10000 {
                4
            } else {
                5
            }
        }
        Part::Copy(s) => s.len(),
    }
}

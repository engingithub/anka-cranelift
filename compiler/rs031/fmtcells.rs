#![no_std]
#![feature(numfmt)]
use core::{fmt::Debug, num::fmt::Part};
#[unsafe(no_mangle)]
pub fn parts(mut parts: core::slice::Iter<'_, Part<'_>>) -> usize {
    let mut sum = 0;
    while let Some(part) = parts.next() {
        match *part {
            Part::Zero(n) => sum += n,
            Part::Num(v) => sum += v as usize,
            Part::Copy(s) => sum += s.len(),
        };
    }
    sum
}
#[unsafe(no_mangle)]
pub fn fields(names: &[&str], values: &[&dyn Debug]) -> usize {
    let mut sum = 0;
    for (name, _) in core::iter::zip(names, values) {
        sum += name.len();
    }
    sum
}

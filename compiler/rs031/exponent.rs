#![no_std]
#![feature(numfmt)]
use core::num::fmt::{Formatted, Part};

#[inline(never)]
#[unsafe(no_mangle)]
fn inspect(f: &Formatted<'_>) -> usize {
    let mut n = f.sign.len();
    for part in f.parts.iter() {
        n = n * 100
            + match *part {
                Part::Zero(count) => count,
                Part::Copy(bytes) => bytes.len(),
                Part::Num(x) => x as usize,
            };
    }
    n
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn exponent(coef: &[u8], exp: &[u8], zeros: usize, sign: u8) -> usize {
    let parts = &[Part::Copy(coef), Part::Zero(zeros), Part::Copy(exp)];
    let sign = if sign == 1 {
        "-"
    } else if sign == 2 {
        "+"
    } else {
        ""
    };
    inspect(&Formatted { sign, parts })
}

#[unsafe(no_mangle)]
pub fn exercise(zeros: usize, sign: u8) -> usize {
    exponent(b"1.23", b"e12", zeros, sign)
}

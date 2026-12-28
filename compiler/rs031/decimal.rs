#![no_std]
use core::cmp::Ordering;
use core::panic::Location;

#[unsafe(no_mangle)]
pub fn coordinates(a: &Location<'_>, b: &Location<'_>, order: i8) -> Ordering {
    order
        .cmp(&0)
        .then_with(move || a.line().cmp(&b.line()))
        .then_with(move || a.column().cmp(&b.column()))
}

#[inline(never)]
fn measure(s: &&str) -> usize {
    s.len()
}

#[inline(never)]
fn twice(f: &impl Fn(usize) -> usize) -> usize {
    f(0) + f(1)
}

#[unsafe(no_mangle)]
pub fn decimal_parts(prefix: &str, postfix: &str, n: u64) -> usize {
    let integer = if n == 0 { None } else { Some(n) };
    let mut digits = [b'7'; 9];
    digits[8] = b'8';
    let end = 2usize;
    let pos = 1usize;
    twice(&|i| {
        let val = match integer {
            Some(x) => x as usize,
            None => 3,
        };
        val + 100 * measure(&prefix)
            + 1000 * measure(&postfix)
            + end
            + pos
            + usize::from(if i == 0 { digits[0] } else { digits[8] })
    })
}

unsafe extern "Rust" {
    fn inspect_width(args: core::fmt::Arguments<'_>) -> usize;
}

#[unsafe(no_mangle)]
pub fn with_width(x: u64, w: usize) -> usize {
    unsafe { inspect_width(format_args!("{x:0<w$}")) }
}

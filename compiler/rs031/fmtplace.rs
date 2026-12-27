#![no_std]
use core::fmt::Arguments;
#[inline(never)]
#[unsafe(no_mangle)]
pub fn many(x: u64, y: u64, z: u64, w: u64, _a: Arguments<'_>, suffix: u64) -> u64 {
    x + y + z + w + suffix
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn relay(x: u64, a: Arguments<'_>, suffix: u64) -> u64 {
    many(x, 2, 3, 4, a, suffix)
}
#[unsafe(no_mangle)]
pub fn caller(x: u64) -> u64 {
    relay(x, format_args!("hello"), 5)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn twice(x: u64, _a: Arguments<'_>, y: u64, _b: Arguments<'_>, z: u64) -> u64 {
    x + y + z
}
#[unsafe(no_mangle)]
pub fn double(x: u64) -> u64 {
    twice(x, format_args!("a"), 2, format_args!("bbb"), 3)
}
#[unsafe(no_mangle)]
pub fn dynamic(x: u64) -> u64 {
    relay(x, format_args!("x={x}"), 8)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn maybe(_x: Option<&u64>, _a: Arguments<'_>, suffix: u64) -> u64 {
    suffix
}
#[unsafe(no_mangle)]
pub fn optional(x: u64) -> u64 {
    maybe(None, format_args!("empty"), x)
}

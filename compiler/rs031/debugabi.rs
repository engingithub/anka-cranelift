#![no_std]
#![allow(internal_features)]
#![feature(fmt_arguments_from_str, panic_internals)]
#[unsafe(no_mangle)]
pub fn template(s: &'static str) -> core::fmt::Arguments<'static> {
    core::fmt::Arguments::from_str(s)
}
#[unsafe(no_mangle)]
pub fn debug_check(x: u64) -> u64 {
    if x == 0 {
        core::panicking::panic_nounwind_fmt(core::fmt::Arguments::from_str("bad input"), false)
    }
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn advance(r: &mut core::ops::Range<u32>) -> u32 {
    let x = r.start;
    if x < r.end {
        r.start = x.wrapping_add(1);
    }
    x
}
#[unsafe(no_mangle)]
pub fn ranged(a: u32, b: u32) -> u64 {
    let mut r = a..b;
    let x = advance(&mut r);
    ((r.start as u64) << 32) | x as u64
}
unsafe extern "C" {
    fn unreachable_pointer(p: *const u8) -> u64;
}
#[unsafe(no_mangle)]
pub fn folded(x: u64) -> u64 {
    if u32::BITS == 32 {
        x
    } else {
        unsafe { unreachable_pointer(x as *const u8) }
    }
}

#![no_std]
#[inline(never)]
fn bits(x: u32) -> u32 {
    x ^ 0x1234
}
#[inline(never)]
fn apply(f: impl Fn(u32) -> u32, x: u32) -> u32 {
    f(x)
}
#[unsafe(no_mangle)]
pub fn entry(x: u32) -> u32 {
    apply(bits, x)
}

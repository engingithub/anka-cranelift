#![no_std]
#[inline(never)]
fn invoke(f: impl FnOnce() -> u64) -> u64 {
    f()
}
#[unsafe(no_mangle)]
pub fn moved(x: u64) -> u64 {
    invoke(move || x.wrapping_add(1))
}
#[unsafe(no_mangle)]
pub fn both(x: u64, y: u64) -> u64 {
    invoke(|| x.wrapping_sub(y))
}
#[inline(never)]
fn again(f: &impl Fn() -> u32) -> u32 {
    f()
}
#[unsafe(no_mangle)]
pub fn read(x: u32) -> u32 {
    again(&|| x)
}

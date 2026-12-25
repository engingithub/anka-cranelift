#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn choose(flag: bool, a: u64, b: u64) -> u64 {
    if flag { a } else { b }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn narrow(x: u64) -> u8 {
    x as u8
}
#[unsafe(no_mangle)]
pub fn route(x: u64, flag: bool) -> u64 {
    let n = narrow(x);
    choose(flag, n as u64, x)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn length(_flag: bool, x: &[u8]) -> usize {
    x.len()
}
#[unsafe(no_mangle)]
pub fn forward(x: &[u8]) -> usize {
    length(true, x)
}
/// # Safety
/// The caller provides a nonempty byte slice.
#[unsafe(no_mangle)]
pub unsafe fn first(x: &[u8]) -> u8 {
    unsafe { *x.as_ptr() }
}

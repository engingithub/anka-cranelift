#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn address(p: *const u8) -> usize {
    p.addr()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn restore(p: *const ()) -> *const u8 {
    p.cast()
}
#[unsafe(no_mangle)]
pub fn through(p: *const ()) -> usize {
    address(restore(p))
}

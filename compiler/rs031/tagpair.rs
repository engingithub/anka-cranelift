#![no_std]
#[repr(C)]
pub struct Links(pub *const u8, pub *const u8);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn swap_links(pair: Links) -> Links {
    Links(pair.1, pair.0)
}
#[unsafe(no_mangle)]
pub fn forward_links(pair: Links) -> Links {
    swap_links(pair)
}

#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn width(b: &[u8]) -> usize {
    b.len()
}
#[unsafe(no_mangle)]
pub fn main() -> usize {
    width(b"Anka64")
}

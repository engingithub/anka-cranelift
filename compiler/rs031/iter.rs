#![no_std]
#![feature(f128)]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn advance(s: &mut core::slice::Iter<'_, u8>) -> u32 {
    match s.next() {
        Some(x) => *x as u32,
        None => 256,
    }
}
#[unsafe(no_mangle)]
pub fn consume(s: &[u8]) -> u32 {
    let mut i = s.iter();
    advance(&mut i) | (advance(&mut i) << 16)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn convert(x: u128) -> f128 {
    x as f128
}
#[unsafe(no_mangle)]
pub fn via(x: u128) -> u128 {
    convert(x).to_bits()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn back(s: &mut core::slice::Iter<'_, u16>) -> u32 {
    match s.next_back() {
        Some(x) => *x as u32,
        None => 65536,
    }
}
#[unsafe(no_mangle)]
pub fn reverse(s: &[u16]) -> u32 {
    let mut i = s.iter();
    back(&mut i) ^ (back(&mut i) << 8)
}

#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn ten(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64, i: u64, j: u64) -> u64 {
    a ^ b ^ c ^ d ^ e ^ f ^ g ^ h ^ i ^ j
}
#[unsafe(no_mangle)]
pub fn caller(x: u64, y: u64) -> u64 {
    ten(1, 2, 3, 4, 5, 6, 7, 8, x, y)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pair(a: u128, b: u128, c: u128, d: u128) -> (u128, u128) {
    (a ^ c, b ^ d)
}
#[unsafe(no_mangle)]
pub fn halves(x: u128, y: u128) -> u128 {
    let p = pair(1, 2, x, y);
    p.0 ^ p.1
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn tagged(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64, i: u64, p: &mut u64) {
    *p = a ^ b ^ c ^ d ^ e ^ f ^ g ^ h ^ i ^ *p;
}
#[unsafe(no_mangle)]
pub fn borrow(x: u64, y: u64) -> u64 {
    let mut z = y;
    tagged(1, 2, 3, 4, 5, 6, 7, 8, x, &mut z);
    z
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn split(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u128) -> u128 {
    h ^ ((a ^ b ^ c ^ d ^ e ^ f ^ g) as u128)
}
#[unsafe(no_mangle)]
pub fn across(x: u128) -> u128 {
    split(1, 2, 3, 4, 5, 6, 8, x)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn length(_: u64, _: u64, _: u64, _: u64, _: u64, _: u64, s: &[u8]) -> usize {
    s.len()
}
#[unsafe(no_mangle)]
pub fn slice(s: &[u8]) -> usize {
    length(1, 2, 3, 4, 5, 6, s)
}
#[unsafe(no_mangle)]
pub fn literal_len() -> usize {
    length(1, 2, 3, 4, 5, 6, b"packet")
}

#![no_std]
#[unsafe(no_mangle)]
pub fn two(a: [u8; 2]) -> u16 {
    u16::from_be_bytes(a)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn sixteen(a: [u8; 16]) -> u128 {
    u128::from_le_bytes(a)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn out16(a: u128) -> [u8; 16] {
    a.to_be_bytes()
}
pub trait Bits {
    type Word;
}
impl Bits for u128 {
    type Word = u128;
}
pub struct Triple<T: Bits> {
    pub m: T::Word,
    pub e: i32,
    pub neg: bool,
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn triple(m: u128, e: i32, neg: bool) -> Triple<u128> {
    Triple { m, e, neg }
}
#[unsafe(no_mangle)]
pub fn take(m: u128, e: i32, neg: bool) -> u128 {
    let t = triple(m, e, neg);
    t.m ^ (t.e as u32 as u128) ^ (t.neg as u128)
}
#[unsafe(no_mangle)]
pub fn roundtrip(x: u128) -> u128 {
    sixteen(out16(x))
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn identity(x: (u64, u64, u64)) -> (u64, u64, u64) {
    x
}
#[unsafe(no_mangle)]
pub fn tuple(a: u64, b: u64, c: u64) -> u64 {
    let x = identity((a, b, c));
    x.0 ^ x.1 ^ x.2
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn halves(x: (u128, u128)) -> (u128, u128) {
    (x.1, x.0)
}
#[unsafe(no_mangle)]
pub fn low(x: u128, y: u128) -> u128 {
    halves((x, y)).0
}

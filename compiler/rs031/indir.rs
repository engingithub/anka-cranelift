#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn wide_shl(x: u128, n: u32) -> u128 {
    x.wrapping_shl(n)
}
#[unsafe(no_mangle)]
pub fn shift(x: u128, n: u32) -> u128 {
    wide_shl(x, n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(x: u64, e: u8) -> Result<u64, u8> {
    if e == 0 { Ok(x) } else { Err(e) }
}
#[unsafe(no_mangle)]
pub fn check(x: u64, e: u8) -> u64 {
    match choose(x, e) {
        Ok(a) => a,
        Err(b) => b as u64,
    }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn signed_pair(a: i128, b: i128) -> i64 {
    (a >> 64) as i64 ^ b as i64
}
#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn make_signed(a: i64) -> i128 {
    a as i128
}
#[unsafe(no_mangle)]
pub fn signed(a: i64, b: i128) -> i64 {
    signed_pair(make_signed(a), b)
}
pub enum Packet {
    Small(u8),
    Medium(u64, u16),
    Large(u128, u128),
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn packet_make(x: u128, n: u8) -> Packet {
    if n == 0 {
        Packet::Small(x as u8)
    } else if n == 1 {
        Packet::Medium(x as u64, n as u16)
    } else {
        Packet::Large(x, 1)
    }
}
#[unsafe(no_mangle)]
pub fn packet_read(x: u128, n: u8) -> u128 {
    match packet_make(x, n) {
        Packet::Small(a) => a as u128,
        Packet::Medium(a, b) => (a ^ b as u64) as u128,
        Packet::Large(a, b) => a ^ (b ^ 1),
    }
}

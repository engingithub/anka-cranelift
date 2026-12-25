#![no_std]

#[inline(never)]
#[unsafe(no_mangle)]
pub fn left(x: i128, n: u32) -> i128 {
    x.rotate_left(n)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn right(x: u128, n: u32) -> u128 {
    x.rotate_right(n)
}

#[unsafe(no_mangle)]
pub fn relay128(n: u32, x: u128) -> u128 {
    right(left(x as i128, n) as u128, 1)
}

// Exercise the cross-word shifts separately from CLIF's rotl.
#[unsafe(no_mangle)]
pub fn by_shifts(x: u128, n: u32) -> u128 {
    let k = n & 127;
    (x << k) | (x >> ((128 - k) & 127))
}

#[unsafe(no_mangle)]
pub fn product64(a: i64, b: i64) -> (i64, bool) {
    a.overflowing_mul(b)
}

#[unsafe(no_mangle)]
pub fn sum128(a: i128, b: i128) -> i128 {
    a.wrapping_add(b)
}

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

#[unsafe(no_mangle)]
pub fn product128(a: i128, b: i128) -> i128 {
    a.wrapping_mul(b)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn optional(x: i128, present: bool) -> Option<i128> {
    if present { Some(x) } else { None }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn relay_option(x: i128, present: bool) -> Option<i128> {
    optional(x, present)
}

#[unsafe(no_mangle)]
pub fn consume(x: i128, present: bool) -> i128 {
    match relay_option(x, present) {
        Some(y) => y,
        None => 17,
    }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn checked128(x: i128, y: i128) -> Option<i128> {
    x.checked_add(y)
}

#[unsafe(no_mangle)]
pub fn checked_value(x: i128, y: i128) -> i128 {
    match checked128(x, y) {
        Some(z) => z,
        None => 17,
    }
}

#[unsafe(no_mangle)]
pub fn difference128(x: i128, y: i128) -> i128 {
    x.wrapping_sub(y)
}

// Keep the intermediate tuple call that unoptimized core uses.
#[inline(never)]
#[unsafe(no_mangle)]
pub fn overflow128(x: i128, y: i128) -> (i128, bool) {
    x.overflowing_add(y)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn checked_tuple(x: i128, y: i128) -> Option<i128> {
    let (sum, overflow) = overflow128(x, y);
    if overflow { None } else { Some(sum) }
}

#[unsafe(no_mangle)]
pub fn tuple_value(x: i128, y: i128) -> i128 {
    match checked_tuple(x, y) {
        Some(sum) => sum,
        None => 17,
    }
}

#[unsafe(no_mangle)]
pub fn signed_product(x: i128, y: i128) -> (i128, bool) {
    x.overflowing_mul(y)
}
#[unsafe(no_mangle)]
pub fn unsigned_product(x: u128, y: u128) -> (u128, bool) {
    x.overflowing_mul(y)
}

macro_rules! leading {
    ($name:ident,$ty:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $ty) -> u32 {
            x.leading_zeros()
        }
    };
}
leading!(lead8, u8);
leading!(lead16, u16);
leading!(lead32, u32);
leading!(lead64, u64);
leading!(lead128, u128);

macro_rules! trailing {
    ($name:ident,$ty:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $ty) -> u32 {
            x.trailing_zeros()
        }
    };
}
trailing!(trail8, u8);
trailing!(trail16, u16);
trailing!(trail32, u32);
trailing!(trail64, u64);
trailing!(trail128, u128);

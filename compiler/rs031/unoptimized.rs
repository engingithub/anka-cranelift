#![no_std]

// Force codegen of the original core methods without MIR inlining.
#[unsafe(no_mangle)]
pub fn raw_overflow(x: i128, y: i128) -> (i128, bool) {
    x.overflowing_add(y)
}

#[unsafe(no_mangle)]
pub fn raw_difference(x: i128, y: i128) -> i128 {
    x.wrapping_sub(y)
}

#[unsafe(no_mangle)]
pub fn raw_multiply(x: i128, y: i128) -> (i128, bool) {
    x.overflowing_mul(y)
}

#[unsafe(no_mangle)]
pub fn raw_leading(x: u8) -> u32 {
    x.leading_zeros()
}

#[unsafe(no_mangle)]
pub fn raw_trailing(x: i8) -> u32 {
    x.trailing_zeros()
}

#[unsafe(no_mangle)]
pub fn raw_escape(x: u8) -> core::ascii::EscapeDefault {
    x.escape_ascii()
}

#[repr(C)]
pub struct Bytes(pub [u8; 8]);

#[unsafe(no_mangle)]
#[inline(never)]
pub fn wrap(x: u64) -> Bytes {
    Bytes(x.to_le_bytes())
}

#[unsafe(no_mangle)]
pub fn relay(x: u64) -> Bytes {
    wrap(x)
}

#![no_std]

#[unsafe(no_mangle)]
pub fn shift(x: i8, count: u32) -> i8 {
    x.wrapping_shl(count)
}

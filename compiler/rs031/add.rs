#![no_std]
#[unsafe(no_mangle)]
pub fn sum(x: i8, y: i8) -> i8 {
    x.wrapping_add(y)
}

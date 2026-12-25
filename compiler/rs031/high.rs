#![no_std]

#[unsafe(no_mangle)]
pub fn overflows(x: usize, y: usize) -> bool {
    x.overflowing_mul(y).1
}

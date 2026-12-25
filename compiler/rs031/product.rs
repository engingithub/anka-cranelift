#![no_std]

#[unsafe(no_mangle)]
pub fn product(x: usize, y: usize) -> usize {
    x * y
}

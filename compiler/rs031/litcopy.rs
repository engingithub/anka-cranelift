#![no_std]
const TABLE: [f64; 6] = [1., 2., 3., 4., -5.25, 6.];
#[unsafe(no_mangle)]
pub fn main() -> u64 {
    TABLE[4].to_bits()
}

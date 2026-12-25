#![no_std]
#[unsafe(no_mangle)]
pub fn fits(radix: u32, signed: bool, digits: &[u8]) -> bool {
    radix <= 16 && digits.len() <= 2 - signed as usize
}

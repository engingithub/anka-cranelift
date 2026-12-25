#![no_std]

#[inline(never)]
#[unsafe(no_mangle)]
pub fn read(value: &u64) -> u64 {
    *value
}

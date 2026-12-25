#![no_std]
use core::num::NonZero;

#[unsafe(no_mangle)]
pub fn nonzero(value: u64) -> u64 {
    match NonZero::new(value) {
        Some(n) => n.get(),
        None => 17,
    }
}

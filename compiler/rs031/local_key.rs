#![no_std]
extern crate std;

use std::thread::{AccessError, LocalKey};

#[unsafe(no_mangle)]
pub fn lookup(
    key: &'static LocalKey<core::cell::Cell<*const ()>>,
    hit: &mut usize,
) -> Result<(), AccessError> {
    key.try_with(|_| *hit = 42)
}

// An identical function field outside std::thread::LocalKey is not a key.
#[cfg(lookalike)]
pub struct Fake(fn(Option<&mut Option<usize>>) -> *const usize);

#[cfg(lookalike)]
impl Fake {
    #[unsafe(no_mangle)]
    pub fn try_with(&'static self) -> *const usize {
        (self.0)(None)
    }
}

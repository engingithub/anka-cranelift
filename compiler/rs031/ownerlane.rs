#![no_std]
extern crate alloc;
use alloc::sync::Arc;

pub struct Error(pub Option<Arc<u32>>);

#[unsafe(no_mangle)]
#[inline(never)]
pub fn carry(e: Error) -> Error {
    e
}

#[unsafe(no_mangle)]
pub fn forward_error(e: Error) -> Error {
    carry(e)
}

#[unsafe(no_mangle)]
pub fn empty_error() -> Error {
    Error(None)
}

#[unsafe(no_mangle)]
pub fn carry_result(r: Result<(), Error>) -> Result<(), Error> {
    r
}

pub struct Wrapper(pub *const u8);

#[unsafe(no_mangle)]
pub fn carry_wrapper(x: Wrapper) -> Wrapper {
    x
}

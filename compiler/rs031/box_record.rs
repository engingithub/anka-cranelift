#![no_std]
extern crate alloc;
use alloc::boxed::Box;
use core::ptr::NonNull;

#[repr(C)]
pub struct Pair {
    a: NonNull<u8>,
    value: usize,
    b: NonNull<u8>,
    other: usize,
    tail: usize,
}

#[unsafe(no_mangle)]
pub fn boxed(pair: Pair) -> Box<Pair> {
    Box::new(pair)
}

#[cfg(raw_destination)]
#[unsafe(no_mangle)]
pub unsafe fn raw(dst: *mut u8, pair: Pair) {
    unsafe { *(dst as *mut Pair) = pair }
}

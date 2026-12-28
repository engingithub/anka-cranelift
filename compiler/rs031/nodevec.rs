#![no_std]
extern crate alloc;
use alloc::vec::Vec;
#[unsafe(no_mangle)]
pub fn get_ptr(x: &Vec<usize>) -> *const usize {
    x.as_ptr()
}

/// The caller must not use or drop the vector after this call.
#[unsafe(no_mangle)]
pub unsafe fn dispose(x: &mut Vec<usize>) {
    unsafe { core::ptr::drop_in_place(x) }
}

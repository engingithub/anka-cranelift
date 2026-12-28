#![no_std]
extern crate alloc;
use alloc::vec::Vec;
#[unsafe(no_mangle)]
pub fn get_ptr(x: &Vec<usize>) -> *const usize {
    x.as_ptr()
}

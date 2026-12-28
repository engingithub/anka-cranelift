#![no_std]
extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
#[unsafe(no_mangle)]
pub fn bytes(x: Box<[u8]>) -> Vec<u8> {
    x.into_vec()
}
#[unsafe(no_mangle)]
pub fn words(x: Box<[u32]>) -> Vec<u32> {
    Vec::from(x)
}
#[unsafe(no_mangle)]
pub fn empty(x: Box<[()]>) -> Vec<()> {
    x.into_vec()
}
#[unsafe(no_mangle)]
pub fn ptrs(x: Box<[*mut u8]>) -> Vec<*mut u8> {
    x.into_vec()
}

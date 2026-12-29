#![no_std]
extern crate alloc;
use alloc::boxed::Box;
#[unsafe(no_mangle)]
pub fn invoke(f: Box<dyn FnOnce() + Send>) {
    f()
}

#[cfg(extra_arg)]
#[unsafe(no_mangle)]
pub fn extra(f: Box<dyn FnOnce(usize) + Send>, n: usize) {
    f(n)
}

#![no_std]
extern crate alloc;
use alloc::sync::{Arc, Weak};
#[unsafe(no_mangle)]
pub unsafe fn release(x: *mut Arc<usize>) {
    unsafe { core::ptr::drop_in_place(x) }
}
#[unsafe(no_mangle)]
pub fn up(x: &Weak<usize>) -> Option<Arc<usize>> {
    x.upgrade()
}
#[unsafe(no_mangle)]
pub fn down(x: &Arc<usize>) -> Weak<usize> {
    Arc::downgrade(x)
}
#[unsafe(no_mangle)]
pub unsafe fn release_weak(x: *mut Weak<usize>) {
    unsafe { core::ptr::drop_in_place(x) }
}
#[unsafe(no_mangle)]
pub fn make(x: usize) -> Arc<usize> {
    Arc::new(x)
}

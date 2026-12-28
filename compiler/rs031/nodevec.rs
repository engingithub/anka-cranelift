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
#[repr(transparent)]
pub struct Guard(pub usize);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}
#[repr(C)]
pub struct Pair(pub Guard, pub Guard);
#[unsafe(no_mangle)]
pub unsafe fn destroy(x: &mut Pair) {
    unsafe { core::ptr::drop_in_place(x) }
}
impl Drop for Pair {
    fn drop(&mut self) {
        self.0.0 = 40;
        self.1.0 = 70;
    }
}

#[unsafe(no_mangle)]
pub unsafe fn destroy_dyn(x: &mut dyn core::any::Any) {
    unsafe { core::ptr::drop_in_place(x) }
}

#![no_std]
#![feature(layout_for_ptr)]
use core::fmt::Debug;

#[unsafe(no_mangle)]
pub unsafe fn dyn_size(p: *const dyn Debug) -> usize {
    unsafe { core::mem::size_of_val_raw(p) }
}

#[unsafe(no_mangle)]
pub unsafe fn dyn_align(p: *const dyn Debug) -> usize {
    unsafe { core::mem::align_of_val_raw(p) }
}

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub unsafe fn wrong(p: *const dyn Debug) -> usize {
    unsafe { (*(p as *const [usize; 3]))[1] }
}

#[repr(C)]
pub struct Prefix<T: ?Sized>(usize, usize, T);

#[unsafe(no_mangle)]
pub unsafe fn tail_size(p: *const Prefix<dyn Debug>) -> usize {
    unsafe { core::mem::size_of_val_raw(p) }
}

#[unsafe(no_mangle)]
pub unsafe fn tail_align(p: *const Prefix<dyn Debug>) -> usize {
    unsafe { core::mem::align_of_val_raw(p) }
}

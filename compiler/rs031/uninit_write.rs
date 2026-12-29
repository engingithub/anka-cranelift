#![no_std]
use core::mem::MaybeUninit;
#[repr(C)]
pub struct Entry(*const u8, usize);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn accept(p: *mut MaybeUninit<Entry>) -> *mut MaybeUninit<Entry> {
    p
}
#[unsafe(no_mangle)]
pub fn advance(items: &mut [MaybeUninit<Entry>]) -> *mut MaybeUninit<Entry> {
    if items.len() > 1 {
        accept(unsafe { items.as_mut_ptr().add(1) })
    } else {
        accept(items.as_mut_ptr())
    }
}

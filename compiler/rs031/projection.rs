#![no_std]
use core::mem::MaybeUninit;
#[inline(never)]
fn element(i: usize, p: *mut [u32]) -> *mut u32 {
    unsafe { &raw mut (*p)[i] }
}
// The returned reference must retain the caller’s slice root.
#[unsafe(no_mangle)]
pub unsafe fn selected(s: &mut [u32], i: usize) -> &mut u32 {
    unsafe { &mut *element(i, s) }
}
#[inline(never)]
fn bytes(p: &mut MaybeUninit<u8>) -> *mut u8 {
    p as *mut MaybeUninit<u8> as *mut u8
}
#[unsafe(no_mangle)]
pub unsafe fn initialized(p: &mut MaybeUninit<u8>) -> &mut u8 {
    unsafe { &mut *bytes(p) }
}

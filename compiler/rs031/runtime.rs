#![no_std]
use core::any::TypeId;
#[unsafe(no_mangle)]
pub fn hash_words(id: TypeId) -> u128 {
    // Pinned core represents a runtime TypeId as two numeric hash words.
    unsafe { core::mem::transmute(id) }
}
// Both ranges must be valid for n bytes. They may overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn relocate(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    unsafe { core::ptr::copy(src, dst, n) };
    dst
}

#![no_std]
use core::ptr::NonNull;

#[unsafe(no_mangle)]
pub fn as_bytes(bytes: &[u8]) -> &[u8] {
    let p = NonNull::from(bytes);
    unsafe { p.as_ref() }
}

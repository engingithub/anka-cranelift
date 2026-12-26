#![no_std]
#![allow(internal_features)]
#![feature(bstr, bstr_internals)]
use core::bstr::ByteStr;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn wrap(x: &[u8]) -> &ByteStr {
    ByteStr::from_bytes(x)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn sub(x: &[u8; 4], n: usize) -> &ByteStr {
    let b: &[u8] = x;
    wrap(unsafe { core::slice::from_raw_parts(b.as_ptr().add(1), n.min(2)) })
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn inspect(x: &ByteStr) -> usize {
    if x.0.is_empty() {
        0
    } else {
        x.0.len() * 256 + usize::from(unsafe { *x.0.as_ptr() })
    }
}
#[unsafe(no_mangle)]
pub fn entry(x: u8) -> usize {
    let b = [42, x, 255, 77];
    let n = usize::from(x != 0) * 2;
    // Offset the base and keep a trailing byte outside the logical view.
    inspect(sub(&b, n))
}

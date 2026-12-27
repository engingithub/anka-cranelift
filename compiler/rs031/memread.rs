#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]
#[unsafe(no_mangle)]
pub unsafe fn compare(a: &[u8], b: &[u8], n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a.as_ptr(), b.as_ptr(), n) }
}
#[unsafe(no_mangle)]
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    a == b
}
#[unsafe(no_mangle)]
pub unsafe fn read_pair(p: *const (f64, f64)) -> (f64, f64) {
    unsafe { core::ptr::read(p) }
}
#[unsafe(no_mangle)]
pub unsafe fn second(p: *const (u32, u32)) -> u32 {
    unsafe { (*p).1 }
}
#[unsafe(no_mangle)]
pub unsafe fn large_equal(a: &[u8; 24], b: &[u8; 24]) -> bool {
    unsafe { core::intrinsics::raw_eq(a, b) }
}
#[repr(C, packed)]
pub struct Packed(u8, u32);
#[unsafe(no_mangle)]
pub unsafe fn packed(p: *const Packed) -> u32 {
    unsafe { (*p).1 }
}
unsafe extern "C" {
    fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32;
}
#[unsafe(no_mangle)]
pub unsafe fn both(a: *const u8, b: *const u8, n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a, b, n).wrapping_sub(memcmp(a, b, n)) }
}

use core::mem::MaybeUninit;

#[unsafe(no_mangle)]
pub fn equal32(a: &[u32], b: &[u32]) -> bool {
    a == b
}
#[unsafe(no_mangle)]
pub unsafe fn compare16(a: &[u16], b: &[u16], n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a.as_ptr() as _, b.as_ptr() as _, n) }
}
#[unsafe(no_mangle)]
pub unsafe fn compare128(a: &[u128], b: &[u128], n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a.as_ptr() as _, b.as_ptr() as _, n) }
}
#[unsafe(no_mangle)]
pub unsafe fn read_init(x: &MaybeUninit<(f64, f64)>) -> (f64, f64) {
    unsafe { x.as_ptr().read() }
}
#[unsafe(no_mangle)]
pub unsafe fn read_word(x: &MaybeUninit<u32>) -> u32 {
    unsafe { x.as_ptr().read() }
}
#[unsafe(no_mangle)]
pub unsafe fn compare24(a: &mut [[u8; 3]], b: &[[u8; 3]], n: usize) -> i32 {
    unsafe { core::intrinsics::compare_bytes(a.as_mut_ptr() as _, b.as_ptr() as _, n) }
}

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

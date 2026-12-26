#![no_std]
#[unsafe(no_mangle)]
pub fn repeat(x: u8) -> u64 {
    u64::from_ne_bytes([x; 8])
}
#[unsafe(no_mangle)]
pub unsafe fn prefix(mut x: u64, b: u8, n: usize) -> u64 {
    unsafe {
        core::ptr::write_bytes((&raw mut x).cast::<u8>(), b, n);
    }
    x
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn swap32(x: u32) -> u32 {
    x.swap_bytes()
}
#[unsafe(no_mangle)]
pub fn via_swap(x: u32) -> u32 {
    swap32(x)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn mix(a: i8, b: u16, c: i32, d: u64) -> i64 {
    a as i64 ^ b as i64 ^ c as i64 ^ d as i64
}
#[unsafe(no_mangle)]
pub fn via_mix(x: u64) -> i64 {
    mix(x as i8, x as u16, x as i32, x)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn xorword(a: i64, b: i64) -> i64 {
    a ^ b
}
#[unsafe(no_mangle)]
pub fn via_word(a: i64, b: i64) -> i64 {
    xorword(a, b)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn write_prefix(x: &mut u64, b: u8, n: usize) {
    unsafe {
        core::ptr::write_bytes((x as *mut u64).cast::<u8>(), b, n);
    }
}
#[unsafe(no_mangle)]
pub unsafe fn via_ref(mut x: u64, b: u8, n: usize) -> u64 {
    unsafe { write_prefix(&mut x, b, n) };
    x
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn fill24(b: u8) -> [u8; 24] {
    [b; 24]
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn narrow(a: i64) -> i8 {
    a as i8
}
#[unsafe(no_mangle)]
pub fn via_narrow(x: i64) -> i64 {
    narrow(x) as i64
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn sixteen(a: [u8; 16]) -> u128 {
    u128::from_le_bytes(a)
}
#[unsafe(no_mangle)]
pub fn make(b: u8) -> u128 {
    sixteen([b; 16])
}

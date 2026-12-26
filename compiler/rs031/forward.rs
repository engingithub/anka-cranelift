#![no_std]

#[unsafe(no_mangle)]
#[inline(never)]
pub fn ge(x: *const (), y: *const ()) -> bool {
    x >= y
}

#[unsafe(no_mangle)]
pub fn forward(x: *const u32, y: *const u32) -> usize {
    ge(x.cast(), y.cast()) as usize
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn equal(x: &i32, y: &i32) -> bool {
    *x == *y
}

#[unsafe(no_mangle)]
pub fn compare(x: i32) -> bool {
    equal(&x, &0x3f800000)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn combine(x: u64, a: &u8, b: &u16, c: &u32, d: &u64) -> u64 {
    x ^ *a as u64 ^ *b as u64 ^ *c as u64 ^ *d
}

#[unsafe(no_mangle)]
pub fn constants(x: u64) -> u64 {
    combine(x, &0xab, &0xcdef, &0xfedcba98, &0x123456789abcdef0)
}

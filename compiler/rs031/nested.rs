#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn checked(a: &i32, b: &i32) -> bool {
    <&i32 as PartialOrd>::lt(&a, &b)
}
#[unsafe(no_mangle)]
pub fn entry(a: i32, b: i32) -> bool {
    checked(&a, &b)
}

#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn set_sign(x: f64, s: &mut i32) -> f64 {
    *s = if x.is_sign_negative() { -1 } else { 1 };
    x
}
#[unsafe(no_mangle)]
pub fn call(x: f64, s: &mut i32) -> f64 {
    set_sign(x, s)
}

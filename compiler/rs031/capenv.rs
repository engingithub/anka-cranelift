#![no_std]
#![feature(f128)]
#[inline(never)]
fn pick(bits: u128, a: impl FnOnce(i32) -> i32, b: impl FnOnce() -> i32) -> i32 {
    if bits == 0 { b() } else { a(17) }
}
#[unsafe(no_mangle)]
pub fn choose(f: f128) -> i32 {
    pick(
        f.to_bits() & (u128::MAX >> 1),
        |x| if f.is_sign_negative() { -x } else { x },
        || {
            if f.is_sign_negative() {
                i32::MIN
            } else {
                i32::MAX
            }
        },
    )
}

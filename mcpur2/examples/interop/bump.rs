#![no_std]

#[unsafe(no_mangle)]
pub extern "C" fn bump(x: i64) -> i64 {
    x.wrapping_add(1)
}

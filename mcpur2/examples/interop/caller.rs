#![no_std]
unsafe extern "C" {
    fn bump(x: i32) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_call(x: i32) -> i32 {
    unsafe { bump(x) }
}

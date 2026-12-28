#![no_std]
use core::panic::PanicInfo;

#[unsafe(no_mangle)]
pub fn line(info: &PanicInfo<'_>) -> u32 {
    match info.location() {
        Some(location) => location.line(),
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn message(info: &PanicInfo<'_>) {
    let _message = info.message();
}

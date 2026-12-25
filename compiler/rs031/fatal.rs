#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]

#[unsafe(no_mangle)]
pub fn fatal() -> ! {
    core::intrinsics::abort()
}

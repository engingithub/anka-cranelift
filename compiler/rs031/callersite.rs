#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]
use core::panic::Location;

#[track_caller]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn site() -> &'static Location<'static> {
    core::intrinsics::caller_location()
}

unsafe extern "Rust" {
    fn observe(location: &Location<'_>) -> usize;
}

#[track_caller]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn relay_location() -> usize {
    unsafe { observe(site()) }
}

#[unsafe(no_mangle)]
pub fn caller_site() -> usize {
    relay_location() - line!() as usize
}

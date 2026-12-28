#![no_std]
use core::ffi::c_void;

#[unsafe(no_mangle)]
pub fn expose_void(p: *const c_void) -> usize {
    p.expose_provenance()
}

#[unsafe(no_mangle)]
pub fn expose_unit(p: *const ()) -> usize {
    p.expose_provenance()
}

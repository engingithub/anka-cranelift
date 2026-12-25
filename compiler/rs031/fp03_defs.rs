#![no_std]
#![feature(f16, f128)]
#![allow(improper_ctypes_definitions)]
// Transport probes only. These definitions never enter the runtime.
#[unsafe(no_mangle)]
pub extern "C" fn fp_pick(_: f32, b: f128, c: u32, d: f128) -> f128 {
    if c == 0 { b } else { d }
}
#[unsafe(no_mangle)]
pub extern "C" fn fp_forward(_: f32, b: f128, _: *mut u8, _: f16) -> f128 {
    b
}
#[unsafe(no_mangle)]
pub extern "C" fn __addtf3(_: f128, y: f128) -> f128 {
    y
}
#[unsafe(no_mangle)]
pub extern "C" fn __addsf3(x: f32, _: f32) -> f32 {
    x
}

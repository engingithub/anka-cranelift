#![no_std]
#![feature(f16, f128, core_intrinsics)]
#![allow(internal_features)]
#![allow(improper_ctypes, improper_ctypes_definitions)]

macro_rules! ops {
    ($t:ty,$add:ident,$sub:ident,$mul:ident,$div:ident) => {
        #[unsafe(no_mangle)]
        pub fn $add(x: $t, y: $t) -> $t {
            x + y
        }
        #[unsafe(no_mangle)]
        pub fn $sub(x: $t, y: $t) -> $t {
            x - y
        }
        #[unsafe(no_mangle)]
        pub fn $mul(x: $t, y: $t) -> $t {
            x * y
        }
        #[unsafe(no_mangle)]
        pub fn $div(x: $t, y: $t) -> $t {
            x / y
        }
    };
}
ops!(f16, add16, sub16, mul16, div16);
ops!(f32, add32, sub32, mul32, div32);
ops!(f64, add64, sub64, mul64, div64);
ops!(f128, add128, sub128, mul128, div128);

unsafe extern "C" {
    fn fp_pick(a: f32, b: f128, c: u32, d: f128) -> f128;
    fn fp_forward(a: f32, b: f128, p: *mut u8, c: f16) -> f128;
}
#[unsafe(no_mangle)]
pub fn mixed_call(a: f32, b: f128, c: u32, d: f128) -> f128 {
    unsafe { fp_pick(a, b, c, d) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn forward(a: f32, b: f128, p: *mut u8, c: f16) -> f128 {
    unsafe { fp_forward(a, b, p, c) }
}

#[unsafe(no_mangle)]
pub fn fused16(x: f16, y: f16, z: f16) -> f16 {
    core::intrinsics::fmaf16(x, y, z)
}

#[unsafe(no_mangle)]
pub fn fused32(x: f32, y: f32, z: f32) -> f32 {
    core::intrinsics::fmaf32(x, y, z)
}

#[unsafe(no_mangle)]
pub fn fused64(x: f64, y: f64, z: f64) -> f64 {
    core::intrinsics::fmaf64(x, y, z)
}

#[unsafe(no_mangle)]
pub fn fused128(x: f128, y: f128, z: f128) -> f128 {
    core::intrinsics::fmaf128(x, y, z)
}

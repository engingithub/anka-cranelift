#![no_std]
#![feature(f16, f128)]
#![allow(improper_ctypes, improper_ctypes_definitions)]

macro_rules! transport {
    ($t:ty, $callee:ident, $caller:ident, $foreign:ident) => {
        unsafe extern "C" {
            fn $foreign(a: $t, flag: u64, b: $t) -> $t;
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn $callee(a: $t, flag: u64, b: $t) -> $t {
            if flag == 0 { a } else { b }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn $caller(a: $t, flag: u64, b: $t) -> $t {
            unsafe { $foreign(a, flag, b) }
        }
    };
}
transport!(f16, rust_h, via_h, c_h);
transport!(f32, rust_s, via_s, c_s);
transport!(f64, rust_d, via_d, c_d);
transport!(f128, rust_q, via_q, c_q);

unsafe extern "C" {
    fn c_pick(a: f32, b: f128, flag: u64, d: f128) -> f128;
    fn c_store(a: f32, b: f128, p: *mut u8, h: f16) -> f128;
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_pick(_: f32, b: f128, flag: u64, d: f128) -> f128 {
    if flag == 0 { b } else { d }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_live(a: f32, b: f128, flag: u64, d: f128) -> f128 {
    let value = unsafe { c_pick(a, d, 1, b) };
    if flag == 0 { value } else { d }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_forward(a: f32, b: f128, p: *mut u8, h: f16) -> f128 {
    unsafe { c_store(a, b, p, h) }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_add(x: f128, y: f128) -> f128 {
    x + y
}

unsafe extern "C" {
    fn c_add(x: f128, y: f128) -> f128;
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_chain(x: f128, y: f128) -> f128 {
    unsafe { c_add(x, y) }
}

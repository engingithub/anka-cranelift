// Rustc emits one diagnostic per #[rustc_abi(debug)] function.
// The checker reads the actual FnAbi modes and attributes from those diagnostics.
#![feature(f16, f128, no_core, lang_items, rustc_attrs)]
#![allow(internal_features, improper_ctypes_definitions)]
#![no_core]

#[lang = "pointee_sized"]
pub trait PointeeSized {}
#[lang = "meta_sized"]
pub trait MetaSized: PointeeSized {}
#[lang = "sized"]
pub trait Sized: MetaSized {}
#[lang = "copy"]
pub trait Copy {}

#[repr(C)]
#[rustc_pass_indirectly_in_non_rustic_abis]
pub struct Marked(usize);

#[repr(transparent)]
pub struct Wrapped(Marked);

#[repr(C)]
pub struct Pair(u64, u64);

#[rustc_abi(debug)]
pub extern "C" fn lanes(_: i8, _: u16, _: u64, _: *const u8) -> i32 {
    0
}

#[rustc_abi(debug)]
pub extern "C" fn indirect(_: Marked, _: Wrapped, _: u128, _: Pair) -> Pair {
    Pair(0, 0)
}

#[rustc_abi(debug)]
pub extern "C" fn empty(_: ()) {}

#[rustc_abi(debug)]
pub extern "C" fn floats(_: f16, _: f32, _: f64, x: f128) -> f128 {
    x
}

#![feature(no_core, lang_items, intrinsics)]
#![allow(internal_features)]
#![no_core]
#[lang = "pointee_sized"]
pub trait PointeeSized {}
#[lang = "meta_sized"]
pub trait MetaSized: PointeeSized {}
#[lang = "sized"]
pub trait Sized: MetaSized {}
#[lang = "copy"]
pub trait Copy {}
impl Copy for u64 {}

pub fn choose(flag: bool, a: u64, b: u64) -> u64 {
    if flag { a } else { b }
}

#[rustc_intrinsic]
pub const fn size_of<T>() -> usize;

#[rustc_intrinsic]
pub const fn align_of<T>() -> usize;

// Measure rustc layout only. No pointer may cross the scalar ABI.
const _: [(); 8] = [(); size_of::<usize>()];
const _: [(); 8] = [(); size_of::<*const u8>()];
const _: [(); 8] = [(); align_of::<*const u8>()];
const _: [(); 16] = [(); size_of::<&[u8]>()];

// Compare the same const evaluation with and without foreign ABI adjustment.
#[cfg(rs01_foreign)]
const extern "C" fn take(_: u64) {}
#[cfg(not(rs01_foreign))]
const fn take(_: u64) {}
const _: () = take(0);

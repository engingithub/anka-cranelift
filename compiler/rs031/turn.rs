#![feature(no_core, lang_items, intrinsics, auto_traits)]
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

#[lang = "freeze"]
pub unsafe auto trait Freeze {}
impl Copy for u8 {}
impl Copy for u32 {}
#[rustc_intrinsic]
pub fn rotate_left<T>(x: T, n: u32) -> T;
#[unsafe(no_mangle)]
pub fn turn(x: u8, n: u32) -> u8 {
    rotate_left(x, n)
}
#[rustc_intrinsic]
pub fn rotate_right<T>(x: T, n: u32) -> T;
#[unsafe(no_mangle)]
pub fn back(x: u64, n: u32) -> u64 {
    rotate_right(x, n)
}

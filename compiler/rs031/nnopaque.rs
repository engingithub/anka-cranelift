#![no_std]
use core::{ptr::NonNull, slice::EscapeAscii};
#[unsafe(no_mangle)]
pub fn inspect(x: &&u64) -> u64 {
    let p = NonNull::from_ref(x);
    unsafe { **p.as_ref() }
}
#[unsafe(no_mangle)]
pub fn relay(x: &u64) -> u64 {
    inspect(&x)
}
#[unsafe(no_mangle)]
pub fn escape<'a>(x: &EscapeAscii<'a>) -> NonNull<()> {
    NonNull::from_ref(x).cast::<()>()
}
#[unsafe(no_mangle)]
pub fn nested(x: &&u64) -> NonNull<()> {
    NonNull::from_ref(x).cast::<()>()
}

#[repr(C)]
pub struct Record<'a> {
    value: &'a u64,
    other: u64,
}
#[unsafe(no_mangle)]
pub fn record(x: &Record<'_>) -> NonNull<()> {
    NonNull::from_ref(x).cast::<()>()
}
#[unsafe(no_mangle)]
pub fn dyn_cell(x: &&dyn core::fmt::Debug) -> NonNull<()> {
    NonNull::from_ref(x).cast::<()>()
}
#[unsafe(no_mangle)]
pub fn text_cell(x: &&str) -> NonNull<()> {
    NonNull::from_ref(x).cast::<()>()
}

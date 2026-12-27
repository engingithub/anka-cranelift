#![no_std]
use core::{
    fmt::{Alignment, Formatter},
    ptr::NonNull,
};
#[unsafe(no_mangle)]
pub fn alignment(f: &Formatter<'_>) -> Option<Alignment> {
    f.align()
}
#[unsafe(no_mangle)]
pub fn reborrow(f: &mut Formatter<'_>) -> Option<Alignment> {
    alignment(f)
}
#[unsafe(no_mangle)]
pub fn slot<'a>(p: NonNull<&'a str>) -> *mut &'a str {
    p.as_ptr()
}
#[unsafe(no_mangle)]
pub fn relay<'a>(p: NonNull<&'a str>) -> *mut &'a str {
    slot(p)
}

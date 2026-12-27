#![no_std]
#![feature(try_trait_v2)]
use core::ops::{ControlFlow, Try};
type P = *const ();
#[unsafe(no_mangle)]
pub fn branch(x: Option<P>) -> ControlFlow<Option<core::convert::Infallible>, P> {
    x.branch()
}
#[unsafe(no_mangle)]
pub fn opt(x: Option<P>) -> Option<P> {
    let p = x?;
    Some(p)
}
#[unsafe(no_mangle)]
pub fn res(x: Result<P, ()>) -> Result<P, ()> {
    let p = x?;
    Ok(p)
}
#[unsafe(no_mangle)]
pub fn flow(x: ControlFlow<(), P>) -> ControlFlow<(), P> {
    let p = x?;
    ControlFlow::Continue(p)
}
#[unsafe(no_mangle)]
pub fn error(x: Result<(), P>) -> Result<(), P> {
    x
}
#[unsafe(no_mangle)]
pub fn null_case() -> Option<P> {
    opt(Some(core::ptr::null()))
}
#[unsafe(no_mangle)]
pub fn empty_case() -> Option<P> {
    opt(None)
}
#[unsafe(no_mangle)]
pub fn typed(x: Option<*mut u32>) -> Option<*mut u32> {
    Some(x?)
}

#[inline(never)]
fn overflow(_: u64, _: u64, _: u64, _: u64, _: u64, _: u64, _: u64, p: Option<P>) -> Option<P> {
    p
}
#[unsafe(no_mangle)]
pub fn packet(p: Option<P>) -> Option<P> {
    overflow(1, 2, 3, 4, 5, 6, 7, p)
}

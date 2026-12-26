#![no_std]
#![feature(try_trait_v2)]
use core::convert::Infallible;
use core::ops::{ControlFlow, Try};
#[inline(never)]
#[unsafe(no_mangle)]
pub fn branch(x: Option<&u8>) -> ControlFlow<Option<Infallible>, &u8> {
    x.branch()
}
#[unsafe(no_mangle)]
pub fn read(x: u8) -> u32 {
    match branch(Some(&x)) {
        ControlFlow::Continue(p) => *p as u32,
        ControlFlow::Break(_) => 256,
    }
}
#[unsafe(no_mangle)]
pub fn empty() -> u32 {
    match branch(None) {
        ControlFlow::Continue(p) => *p as u32,
        ControlFlow::Break(_) => 256,
    }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn stop(x: Option<&mut u64>) -> ControlFlow<&mut u64, ()> {
    match x {
        Some(p) => ControlFlow::Break(p),
        None => ControlFlow::Continue(()),
    }
}
#[unsafe(no_mangle)]
pub fn write(mut x: u64) -> u64 {
    if let ControlFlow::Break(p) = stop(Some(&mut x)) {
        *p = 42;
    }
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn replace(x: &mut [u64; 2]) -> u64 {
    let old = x[1];
    x[1] = 77;
    old
}
#[unsafe(no_mangle)]
pub unsafe fn forward(p: *mut [u64; 2]) -> u64 {
    unsafe { replace(&mut *p) }
}

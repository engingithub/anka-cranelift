#![no_std]
#![feature(panic_internals)]
#![allow(internal_features)]
use core::{fmt::Arguments, panicking::AssertKind};
#[inline(never)]
fn present(_: Arguments<'_>) -> usize {
    1
}
#[inline(never)]
fn borrowed(message: &Arguments<'_>) -> usize {
    present(*message)
}
#[track_caller]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn receive(k: AssertKind, a: &usize, b: &usize, m: Option<Arguments<'_>>) -> usize {
    *a + *b
        + k as usize
        + (match m {
            Some(message) => borrowed(&message),
            None => 0,
        })
}
#[unsafe(no_mangle)]
pub fn bare(a: usize) -> usize {
    let b = 5;
    relay_assert(AssertKind::Eq, &a, &b, None)
}
#[unsafe(no_mangle)]
pub fn message(a: usize) -> usize {
    let b = 5;
    receive(AssertKind::Ne, &a, &b, Some(format_args!("length")))
}
#[inline(never)]
#[track_caller]
#[unsafe(no_mangle)]
pub fn relay_assert(k: AssertKind, a: &usize, b: &usize, m: Option<Arguments<'_>>) -> usize {
    receive(k, a, b, m)
}
#[unsafe(no_mangle)]
pub fn dynamic_assert(a: usize) -> usize {
    let b = 5;
    relay_assert(AssertKind::Eq, &a, &b, Some(format_args!("bad {a}")))
}
#[repr(C)]
pub struct Packet {
    lo: usize,
    hi: usize,
    data: [u64; 14],
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn assemble(lo: usize, hi: usize, data: [u64; 14]) -> Packet {
    Packet { lo, hi, data }
}
#[unsafe(no_mangle)]
pub fn build_packet(a: u64) -> u64 {
    let b = 11;
    let p = assemble(17, 23, [a, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, b]);
    p.lo as u64 + p.hi as u64 + p.data[0] + p.data[7] + p.data[13]
}

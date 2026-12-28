#![no_std]
#![feature(numfmt)]
use core::num::fmt::Part;

#[inline(never)]
#[unsafe(no_mangle)]
fn inspect_bytes(bytes: &[u8]) -> usize {
    if bytes.len() == 0 {
        0
    } else {
        bytes[0] as usize + bytes.len()
    }
}

#[unsafe(no_mangle)]
pub fn inspect_part(p: &Part<'_>) -> usize {
    match *p {
        Part::Zero(n) => n,
        Part::Num(v) => v as usize,
        Part::Copy(bytes) => inspect_bytes(bytes),
    }
}

#[inline(never)]
fn inspect_empty(bytes: &[u8; 0]) -> usize {
    inspect_bytes(bytes)
}

#[unsafe(no_mangle)]
pub fn empty_bytes() -> usize {
    inspect_empty(&[])
}

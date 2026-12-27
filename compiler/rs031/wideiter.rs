#![no_std]
#![allow(internal_features)]
#![feature(wtf8_internals)]
use core::wtf8::EncodeWide;
struct CodeUnit(u16);
#[unsafe(no_mangle)]
pub fn wide_units(x: EncodeWide<'_>) -> u64 {
    let mut out = 0u64;
    for CodeUnit(unit) in x.map(CodeUnit) {
        out = (out << 16) | u64::from(unit);
    }
    out
}

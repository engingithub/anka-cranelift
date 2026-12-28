#![no_std]
#![feature(ascii_char)]
use core::ascii::Char;

#[inline(never)]
#[unsafe(no_mangle)]
pub fn one(x: &Char) -> &[Char; 1] {
    unsafe { &*(x as *const Char).cast::<[Char; 1]>() }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn change(x: &mut u16) -> &mut [u16; 1] {
    unsafe { &mut *(x as *mut u16).cast::<[u16; 1]>() }
}

#[unsafe(no_mangle)]
pub fn exercise(x: &Char, y: &mut u16) -> u16 {
    let a = change(y);
    a[0] = one(x)[0] as u16;
    *y
}

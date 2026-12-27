#![no_std]
#![feature(fmt_arguments_from_str)]
use core::fmt::Arguments;
#[unsafe(no_mangle)]
pub fn escaped(x: &core::slice::EscapeAscii<'_>) {
    panic!("value {}", *x)
}
#[unsafe(no_mangle)]
pub fn text(x: &'static str) -> Arguments<'static> {
    Arguments::from_str(x)
}

#[unsafe(no_mangle)]
pub fn empty() -> Arguments<'static> {
    text("")
}
#[unsafe(no_mangle)]
pub fn sample() -> Arguments<'static> {
    text("a\0é")
}

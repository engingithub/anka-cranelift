#![no_std]
use core::fmt::{self, Arguments};

#[unsafe(no_mangle)]
#[inline(never)]
pub fn copy<'a>(x: &Arguments<'a>) -> Arguments<'a> {
    *x
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn relay<'a>(x: &Arguments<'a>) -> Arguments<'a> {
    copy(x)
}
#[unsafe(no_mangle)]
pub fn local() -> Arguments<'static> {
    relay(&format_args!("hello"))
}

struct Value(u64);
impl fmt::Display for Value {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 73 {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}
unsafe extern "Rust" {
    fn consume(x: Arguments<'_>) -> u64;
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn render(x: &Arguments<'_>) -> u64 {
    unsafe { consume(format_args!("outer {}", *x)) }
}
#[unsafe(no_mangle)]
pub fn nested(n: u64) -> u64 {
    render(&format_args!("inner {}", Value(n)))
}

#![no_std]
#[repr(C)]
pub struct Wrapper<'a> {
    pub text: Option<core::str::Chars<'a>>,
    pub state: usize,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn make(s: &str) -> Wrapper<'_> {
    Wrapper {
        text: Some(s.chars()),
        state: 7,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn empty(x: u8) -> Wrapper<'static> {
    Wrapper {
        text: None,
        state: x as usize,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn absent(x: u8) -> Wrapper<'static> {
    empty(x)
}
#[unsafe(no_mangle)]
pub fn state(x: u8) -> usize {
    absent(x).state
}
#[unsafe(no_mangle)]
pub fn test(x: u8) -> usize {
    let a = [x & 127, 0xc3, 0xa9];
    let s = unsafe { core::str::from_utf8_unchecked(&a) };
    let w = make(s);
    w.state
}

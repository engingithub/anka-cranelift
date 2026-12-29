#![no_std]
extern crate alloc;
use alloc::boxed::Box;

pub type Token = Result<(&'static usize, bool), &'static usize>;
#[repr(u8)]
pub enum Text {
    First(&'static [u8]),
    Second(&'static [u8]),
    Inline([u8; 23]),
}
#[repr(C)]
pub struct Link {
    pub text: Text,
    pub start: usize,
    pub end: usize,
    pub kind: u8,
}
pub trait Sink {
    fn small(&mut self, value: Token);
    fn large(&mut self, value: Link) -> [usize; 3];
}
#[unsafe(no_mangle)]
pub fn small(s: &mut Box<dyn Sink>, v: Token) {
    s.small(v)
}
#[unsafe(no_mangle)]
pub fn large(s: &mut Box<dyn Sink>, v: Link) -> [usize; 3] {
    s.large(v)
}
#[cfg(altered)]
#[unsafe(no_mangle)]
pub fn changed(s: &mut Box<dyn Sink>, mut v: Link) -> [usize; 3] {
    v.kind = 1;
    s.large(v)
}
#[unsafe(no_mangle)]
pub fn large_target(s: &mut usize, v: Link) -> [usize; 3] {
    [v.start, v.end, *s]
}
#[unsafe(no_mangle)]
pub fn small_target(s: &mut usize, v: Token) {
    *s = match v {
        Ok(_) => 17,
        Err(_) => 31,
    };
}

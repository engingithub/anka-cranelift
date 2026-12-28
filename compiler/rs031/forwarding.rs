#![no_std]
extern crate alloc;
use alloc::vec::Vec;

pub struct Token(pub *const u8);
#[repr(C)]
pub struct State {
    pub token: Token,
    pub count: usize,
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn count(x: &State) -> usize {
    x.count
}

#[unsafe(no_mangle)]
pub fn nested(x: &&State) -> usize {
    count(*x)
}

#[unsafe(no_mangle)]
pub fn update(x: &mut State, n: usize) -> usize {
    let old = count(x);
    x.count = n;
    old
}

#[unsafe(no_mangle)]
pub unsafe fn cut(v: &mut Vec<Token>, n: usize) -> usize {
    let old = v.len();
    unsafe { v.set_len(n) };
    old
}

#[inline(never)]
fn invoke(f: impl FnOnce() -> usize) -> usize {
    f()
}

#[unsafe(no_mangle)]
pub fn captured(x: &State) -> usize {
    invoke(move || x.count)
}

#[unsafe(no_mangle)]
pub fn vector_len(v: &mut Vec<Token>) -> usize {
    v.as_mut_slice().len()
}

#[unsafe(no_mangle)]
pub fn vector_capacity(v: &mut Vec<Token>) -> usize {
    v.capacity()
}

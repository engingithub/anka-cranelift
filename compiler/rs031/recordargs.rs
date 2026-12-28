#![no_std]

pub struct Token(pub *const u8);

#[repr(C)]
pub struct State {
    pub token: Token,
    pub count: usize,
    pub extra: usize,
}

#[unsafe(no_mangle)]
pub fn set_count(s: &mut State, n: usize) -> usize {
    let old = s.count;
    s.count = n;
    old
}

#[unsafe(no_mangle)]
pub fn consume(mut s: State, n: usize) -> usize {
    s.count = n;
    s.count
}

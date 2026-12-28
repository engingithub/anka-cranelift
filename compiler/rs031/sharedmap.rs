#![no_std]

pub struct Token(pub *const u8);

#[repr(C)]
pub struct Descriptor {
    pub ptr: *const u8,
    pub len: usize,
    pub next: Token,
}

#[unsafe(no_mangle)]
pub fn read_len(d: &Descriptor) -> usize {
    d.len
}

#[unsafe(no_mangle)]
pub fn read_next(d: &Descriptor) -> Token {
    Token(d.next.0)
}

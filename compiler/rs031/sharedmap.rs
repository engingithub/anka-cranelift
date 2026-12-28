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

#[unsafe(no_mangle)]
pub unsafe fn raw_len(d: *const Descriptor) -> usize {
    unsafe { (*d).len }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_next(d: *const Descriptor) -> Token {
    unsafe { Token((*d).next.0) }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn relay_items(d: &mut [Descriptor]) -> &mut [Descriptor] {
    d
}
#[unsafe(no_mangle)]
pub fn item_count(d: &mut [Descriptor]) -> usize {
    relay_items(d).len()
}

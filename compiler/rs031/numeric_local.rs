#![no_std]

#[repr(C)]
pub struct Parent {
    tag: *const u8,
    words: [u64; 6],
}

#[inline(never)]
fn consume(words: [u64; 6]) -> u64 {
    words[0] ^ words[5]
}

#[unsafe(no_mangle)]
pub fn numeric(parent: &Parent) -> u64 {
    consume(parent.words)
}

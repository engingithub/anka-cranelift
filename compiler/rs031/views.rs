#![no_std]

#[inline(never)]
#[unsafe(no_mangle)]
pub fn bytes_of(s: &str) -> &[u8] {
    s.as_bytes()
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn keep(b: &[u8]) -> &[u8] {
    b
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn first(b: &[u8]) -> u64 {
    if b.is_empty() {
        0
    } else {
        // SAFETY: the nonempty slice contains at least one byte.
        unsafe { *b.as_ptr() as u64 }
    }
}
#[unsafe(no_mangle)]
pub fn main() -> u64 {
    let a = bytes_of("Élan");
    let b = keep(b"Z");
    (first(a) << 16) | (first(b) << 8) | (a.len() as u64)
}

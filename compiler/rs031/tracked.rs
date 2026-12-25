#![no_std]
unsafe extern "Rust" {
    #[track_caller]
    fn inspect(n: u32);
}
#[track_caller]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn relay(n: u32, b: &[u8]) -> usize {
    unsafe {
        inspect(n);
        inspect(n);
    }
    if b.is_empty() {
        0
    } else {
        // SAFETY: the slice is nonempty and both calls have returned.
        unsafe { *b.as_ptr() as usize }
    }
}
#[unsafe(no_mangle)]
pub fn main() -> usize {
    relay(42, b"Anka64")
}

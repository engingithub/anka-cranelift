#![no_std]
use core::ptr::NonNull;

#[repr(C)]
struct Pair(usize, usize);

#[inline(never)]
fn total(p: &Pair) -> usize {
    p.0 + p.1
}

#[inline(never)]
fn invoke(f: impl FnOnce() -> usize) -> usize {
    f()
}

// The second borrow makes rustc pass the environment as two pointer lanes.
#[unsafe(no_mangle)]
pub fn capture_pair(x: usize, token: &NonNull<u8>) -> usize {
    let p = &Pair(x, 5);
    invoke(move || {
        let _token = token;
        total(p)
    })
}

#[unsafe(no_mangle)]
pub fn capture_prefix(x: usize, token: &NonNull<u8>) -> usize {
    let pair = Pair(x, 5);
    let p = &pair.0;
    total(&pair) + invoke(move || {
        let _token = token;
        *p
    })
}

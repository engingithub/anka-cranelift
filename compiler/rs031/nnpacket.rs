#![no_std]
use core::ptr::NonNull;
#[inline(never)]
unsafe fn two(x: NonNull<u64>, mut y: NonNull<u64>, k: u64) -> u64 {
    unsafe {
        *y.as_mut() = *x.as_ref() ^ k;
        *y.as_ref()
    }
}
#[inline(never)]
unsafe fn full(
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    e: u64,
    f: u64,
    g: u64,
    h: u64,
    mut y: NonNull<u64>,
    k: u64,
) -> u64 {
    unsafe {
        *y.as_mut() = a ^ b ^ c ^ d ^ e ^ f ^ g ^ h ^ k;
        *y.as_ref()
    }
}
#[inline(never)]
unsafe fn last(a: u64, b: u64, c: u64, d: u64, mut y: NonNull<u64>) -> u64 {
    unsafe {
        *y.as_mut() = a ^ b ^ c ^ d;
        *y.as_ref()
    }
}
#[unsafe(no_mangle)]
pub fn split(x: &u64, y: &mut u64) -> u64 {
    unsafe { two(NonNull::from_ref(x), NonNull::from_mut(y), 11) }
}
#[unsafe(no_mangle)]
pub unsafe fn denied(x: &u64, y: &u64) -> u64 {
    unsafe { two(NonNull::from_ref(x), NonNull::from_ref(y), 11) }
}
#[unsafe(no_mangle)]
pub fn packet(x: &u64, y: &mut u64) -> u64 {
    unsafe { full(1, 2, 4, 8, 16, 32, 64, 128, NonNull::from_mut(y), *x) }
}
#[unsafe(no_mangle)]
pub fn partial(x: &u64, y: &mut u64) -> u64 {
    unsafe { last(1, 2, 4, *x, NonNull::from_mut(y)) }
}
#[unsafe(no_mangle)]
pub unsafe fn short(x: &u64, y: &mut [u8; 6]) -> u64 {
    unsafe {
        full(
            1,
            2,
            4,
            8,
            16,
            32,
            64,
            128,
            NonNull::from_mut(y).cast::<u64>(),
            *x,
        )
    }
}

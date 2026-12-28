#![no_std]
use core::ptr::NonNull;
#[unsafe(no_mangle)]
pub fn read(x: &u64) -> u64 {
    let p = NonNull::from_ref(x);
    unsafe { *p.as_ref() }
}
#[unsafe(no_mangle)]
pub fn change(x: &mut u64) -> u64 {
    let mut p = NonNull::from_mut(x).cast::<()>().cast::<u64>();
    unsafe {
        *p.as_mut() = 73;
        *p.as_ptr()
    }
}
#[unsafe(no_mangle)]
pub fn erased(x: &core::cell::BorrowError) -> *mut () {
    NonNull::from_ref(x).cast::<()>().as_ptr()
}
#[unsafe(no_mangle)]
pub unsafe fn window(x: &mut [u8; 6], i: usize) -> u8 {
    let p = NonNull::from_mut(x)
        .cast::<u64>()
        .cast::<u8>()
        .as_ptr()
        .wrapping_add(i);
    unsafe {
        *p = 81;
        *p
    }
}
#[unsafe(no_mangle)]
pub unsafe fn oversized(x: &[u8; 6]) -> u64 {
    let p = NonNull::from_ref(x).cast::<u64>();
    unsafe { *p.as_ref() }
}
#[inline(never)]
unsafe fn write(mut p: NonNull<u64>) -> u64 {
    unsafe {
        *p.as_mut() = 99;
        *p.as_ref()
    }
}
#[unsafe(no_mangle)]
pub fn writable(x: &mut u64) -> u64 {
    unsafe { write(NonNull::from_mut(x)) }
}
#[unsafe(no_mangle)]
pub unsafe fn shared(x: &u64) -> u64 {
    unsafe { write(NonNull::from_ref(x)) }
}
#[unsafe(no_mangle)]
pub fn field(x: &[u64; 2]) -> u64 {
    unsafe { NonNull::from_ref(x).as_ref()[1] }
}
#[unsafe(no_mangle)]
pub fn empty() -> *mut () {
    NonNull::from_ref(&()).as_ptr()
}
#[unsafe(no_mangle)]
pub fn count(x: &[u32]) -> usize {
    NonNull::from_ref(x).as_ptr().len()
}
#[unsafe(no_mangle)]
pub fn count_mut(x: &mut [u32]) -> usize {
    NonNull::from_mut(x).as_ptr().len()
}

// Casting through a large pointer-bearing node cannot widen the six-byte
// view or materialize the node as an inline byte buffer.
#[repr(C)]
struct Node {
    parent: Option<NonNull<Node>>,
    data: [u8; 8192],
}

#[unsafe(no_mangle)]
pub unsafe fn node_window(x: &mut [u8; 6], i: usize) -> u8 {
    let p = NonNull::from_mut(x)
        .cast::<u8>()
        .cast::<Node>()
        .cast::<u8>()
        .as_ptr()
        .wrapping_add(i);
    unsafe {
        *p = 81;
        *p
    }
}

#![no_std]
use core::mem::MaybeUninit;
use core::ptr::{self, NonNull};

type Edge = MaybeUninit<NonNull<u8>>;

#[repr(C)]
pub struct Branch {
    pub parent: Edge,
    pub tail: usize,
    pub edges: [Edge; 4],
}

#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn move_edges(src: &mut [Edge], dst: &mut [Edge], n: usize) {
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), n) }
}

#[unsafe(no_mangle)]
pub unsafe fn move_branch(src: &mut Branch, dst: &mut Branch) {
    unsafe {
        move_edges(
            src.edges.as_mut_slice().get_unchecked_mut(1..3),
            dst.edges.as_mut_slice(),
            2,
        );
    }
}

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub unsafe fn wrong(src: &mut [MaybeUninit<NonNull<i8>>], dst: &mut [Edge], n: usize) {
    unsafe { ptr::copy_nonoverlapping(src.as_ptr() as *const Edge, dst.as_mut_ptr(), n) }
}

#![no_std]
use core::ptr::NonNull;

#[repr(C)]
pub struct Split(NonNull<u8>, u64, NonNull<u8>, u64, u64);
#[repr(C)]
pub struct Handle(NonNull<u8>, u64, u64);

#[inline(never)]
fn insert(split: Split, handle: Handle) -> (Option<Split>, Handle) {
    (Some(split), handle)
}
#[inline(never)]
fn change(split: Split) -> Split {
    split
}
#[unsafe(no_mangle)]
pub fn paired(split: Split, handle: Handle) -> Handle {
    let (split, handle) = match insert(split, handle) {
        (None, h) => return h,
        #[cfg(not(reordered))]
        (Some(s), h) => (change(s), h),
        #[cfg(reordered)]
        (Some(s), h) => (change(s), Handle(h.0, h.2, h.1)),
    };
    Handle(handle.0, split.1 ^ handle.1, split.4 ^ handle.2)
}

#[unsafe(no_mangle)]
pub fn twins(a: Split, b: Split) -> Handle {
    let (left, right) = (change(a), change(b));
    Handle(right.0, left.1 ^ right.1, left.4 ^ right.4)
}

#[unsafe(no_mangle)]
pub fn scalar(a: Split, code: u32) -> Handle {
    let (left, right) = (a, code);
    Handle(left.0, left.1 ^ right as u64, left.4)
}

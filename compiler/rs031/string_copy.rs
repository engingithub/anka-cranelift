#![no_std]
#![feature(rustc_attrs)]
#![allow(internal_features)]
use core::{
    mem::MaybeUninit,
    ptr::{self, NonNull},
};

// Mirror the pinned std diagnostic item and its capacity niche in a
// no_std fixture, without linking a guest standard library.
#[repr(transparent)]
#[rustc_layout_scalar_valid_range_end(0x7fff_ffff_ffff_ffff)]
pub struct Cap(usize);
#[rustc_diagnostic_item = "OsString"]
#[repr(C)]
pub struct OsString(Cap, NonNull<u8>, usize);

type Key = MaybeUninit<OsString>;
type Value = MaybeUninit<Option<OsString>>;
#[repr(C)]
pub struct Node {
    parent: NonNull<u8>,
    keys: [Key; 3],
    values: [Value; 3],
}

#[inline(never)]
unsafe fn transfer<T>(src: &mut [MaybeUninit<T>], dst: &mut [MaybeUninit<T>], count: usize) {
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), count) }
}

#[unsafe(no_mangle)]
pub unsafe fn move_strings(src: &mut Node, dst: &mut Node, n: usize) {
    unsafe {
        transfer(
            src.keys.as_mut_slice().get_unchecked_mut(1..3),
            dst.keys.as_mut_slice(),
            n,
        );
        transfer(
            src.values.as_mut_slice(),
            dst.values.as_mut_slice().get_unchecked_mut(1..3),
            n,
        );
    }
}

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub unsafe fn wrong(src: &mut [Value], dst: &mut [Key], n: usize) {
    unsafe { ptr::copy_nonoverlapping(src.as_ptr() as *const Key, dst.as_mut_ptr(), n) }
}

#[cfg(wrong_array)]
#[unsafe(no_mangle)]
pub unsafe fn cast_array(src: &mut Node, dst: &mut Node) {
    unsafe {
        let keys = &mut *(&raw mut src.values as *mut [Key; 3]);
        transfer(keys.as_mut_slice(), dst.keys.as_mut_slice(), 1);
    }
}

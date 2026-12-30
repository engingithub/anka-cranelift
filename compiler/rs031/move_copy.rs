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

#[repr(C)]
pub struct Entry(NonNull<u8>, usize);

macro_rules! shift {
    ($name:ident, $t:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe fn $name(slice: &mut [MaybeUninit<$t>], from: usize, to: usize, n: usize) {
            let base = slice.as_mut_ptr();
            unsafe { ptr::copy(base.add(from), base.add(to), n) }
        }
    };
}
shift!(shift_edges, NonNull<u8>);
shift!(shift_records, Entry);
shift!(shift_keys, OsString);
shift!(shift_values, Option<OsString>);

#[cfg(wrong_step)]
#[unsafe(no_mangle)]
pub unsafe fn cast_step(slice: &mut [MaybeUninit<NonNull<i8>>]) {
    let base = slice.as_mut_ptr() as *mut MaybeUninit<NonNull<u8>>;
    unsafe { ptr::copy(base, base.add(1), 2) }
}

#[repr(C)]
pub struct Parent {
    pub entries: [MaybeUninit<Entry>; 5],
}
#[unsafe(no_mangle)]
pub unsafe fn shift_parent(node: &mut Parent, from: usize, to: usize, n: usize) {
    let entries = node.entries.as_mut_slice();
    unsafe { shift_records(entries.get_unchecked_mut(0..4), from, to, n) }
}

#[cfg(two_roots)]
#[unsafe(no_mangle)]
pub unsafe fn unrelated(a: &mut [MaybeUninit<Entry>], b: &mut [MaybeUninit<Entry>]) {
    unsafe { ptr::copy(a.as_mut_ptr(), b.as_mut_ptr(), 1) }
}

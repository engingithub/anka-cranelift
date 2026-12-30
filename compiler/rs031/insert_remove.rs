#![no_std]
use core::{
    mem::MaybeUninit,
    ptr::{self, NonNull},
};

#[repr(C)]
pub struct Entry(usize, NonNull<u8>, usize);
type Cell = MaybeUninit<Entry>;
#[cfg(any(escape, wrong_cell))]
type Edge = MaybeUninit<NonNull<u8>>;

macro_rules! insert {
    ($name:ident, $t:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe fn $name(slice: &mut [MaybeUninit<$t>], idx: usize, value: $t) {
            let len = slice.len();
            let base = slice.as_mut_ptr();
            unsafe {
                if len > idx + 1 {
                    ptr::copy(base.add(idx), base.add(idx + 1), len - idx - 1);
                }
                (*base.add(idx)).write(value);
            }
        }
    };
}
insert!(insert_entry, Entry);
insert!(insert_edge, NonNull<Entry>);

#[unsafe(no_mangle)]
pub unsafe fn remove_entry(slice: &mut [Cell], idx: usize) -> Entry {
    let base = slice.as_mut_ptr();
    unsafe {
        let value = (*base.add(idx)).assume_init_read();
        ptr::copy(base.add(idx + 1), base.add(idx), slice.len() - idx - 1);
        value
    }
}

#[cfg(escape)]
#[unsafe(no_mangle)]
pub unsafe fn escape(slice: &mut [Edge], value: NonNull<u8>) -> &mut NonNull<u8> {
    let base = slice.as_mut_ptr();
    unsafe {
        ptr::copy(base, base.add(1), 1);
        (*base.add(0)).write(value)
    }
}

#[cfg(wrong_cell)]
#[unsafe(no_mangle)]
pub unsafe fn wrong(slice: &mut [Edge], value: NonNull<i8>) {
    let base = slice.as_mut_ptr();
    unsafe {
        ptr::copy(base, base.add(1), 1);
        (*(base.add(0) as *mut MaybeUninit<NonNull<i8>>)).write(value);
    }
}

// The two variants exchange a scalar and a tag at offsets 8 and 16.
#[repr(u8)]
pub enum Mixed {
    First(usize, NonNull<u8>, usize),
    Second(NonNull<u8>, usize, usize),
}
insert!(insert_mixed, Mixed);

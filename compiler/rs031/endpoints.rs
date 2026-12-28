#![no_std]
use core::{
    iter::{Skip, Zip},
    slice::{Iter, IterMut},
};

#[unsafe(no_mangle)]
pub unsafe fn signed_delta(end: *const u8, origin: *const u8) -> isize {
    unsafe { end.offset_from(origin) }
}

type Pairs<'a> = Skip<Zip<Iter<'a, u16>, IterMut<'a, u32>>>;

#[unsafe(no_mangle)]
pub fn consume(it: &mut Pairs<'_>) -> u32 {
    if let Some((src, dst)) = it.next() {
        *dst = *src as u32;
        *dst
    } else {
        0
    }
}

#![no_std]

#[unsafe(no_mangle)]
pub fn convert(x: Option<&char>) -> Result<&char, ()> {
    x.ok_or(())
}

use core::ptr::NonNull;
#[repr(transparent)]
pub struct Item(NonNull<u8>);
pub struct Pair(pub Item, pub Item);
pub struct Counted(pub Item, pub usize);

#[inline(never)]
fn choose<T>(x: T, found: bool) -> Option<T> {
    if found { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn pair(x: Pair, found: bool) -> Option<Pair> {
    choose(x, found)
}

#[unsafe(no_mangle)]
pub fn counted(x: Counted, found: bool) -> Option<Counted> {
    choose(x, found)
}

#[cfg(integer)]
#[unsafe(no_mangle)]
pub unsafe fn invalid(p: Counted, found: bool, bits: usize) -> Option<Counted> {
    mixed(p, found, bits, ())
}

#[cfg(integer)]
#[inline(never)]
fn mixed<T>(p: Counted, found: bool, bits: usize, _drop: T) -> Option<Counted> {
    if found {
        Some(p)
    } else {
        unsafe { core::mem::transmute::<[usize; 2], Option<Counted>>([bits, 1]) }
    }
}

extern crate alloc;
use core::{mem::ManuallyDrop, ops::Range};

pub enum Message {
    Text(&'static str),
    Owned(ManuallyDrop<alloc::string::String>),
    Unknown,
}

#[unsafe(no_mangle)]
pub fn bounds(x: Result<Range<usize>, Message>) -> Range<usize> {
    x.unwrap_or_else(|_| 21..34)
}

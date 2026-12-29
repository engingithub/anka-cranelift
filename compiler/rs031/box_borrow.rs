#![no_std]

extern crate alloc;
use alloc::boxed::Box;
use core::ptr::NonNull;

#[repr(C)]
pub struct Record {
    tag: NonNull<u8>,
    count: usize,
    other: NonNull<u8>,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn owner(x: Box<Record>) -> Box<Record> {
    x
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn update(tag: NonNull<u8>, dest: &mut Record) -> usize {
    dest.tag = tag;
    dest.count = 9;
    dest.count
}

#[cfg(not(wrong_type))]
#[unsafe(no_mangle)]
pub fn reborrow(x: Box<Record>, tag: NonNull<u8>) -> Box<Record> {
    let mut x = owner(x);
    update(tag, &mut x);
    x
}

// Same layout, different monomorphized pointee.
#[cfg(wrong_type)]
#[repr(C)]
pub struct Other(NonNull<u8>, usize, NonNull<u8>);

#[cfg(wrong_type)]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn change(tag: NonNull<u8>, dest: &mut Other) {
    dest.0 = tag;
}

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn mismatch(x: Box<Record>, tag: NonNull<u8>) -> Box<Record> {
    let mut x = owner(x);
    change(tag, unsafe { core::mem::transmute::<&mut Record, &mut Other>(&mut x) });
    x
}

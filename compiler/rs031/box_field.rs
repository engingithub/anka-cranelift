#![no_std]

extern crate alloc;
use alloc::boxed::Box;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

#[repr(C)]
pub struct Header {
    parent: NonNull<u8>,
    spare: MaybeUninit<u16>,
    len: u16,
    value: usize,
}

#[repr(C)]
pub struct Node {
    data: Header,
    edge: NonNull<u8>,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn owner(x: Box<Node>) -> Box<Node> {
    x
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn update(data: &mut Header) {
    data.len = 513;
}

#[unsafe(no_mangle)]
pub fn inspect(x: Box<Node>, out: &mut u16) -> Box<Node> {
    let mut x = owner(x);
    update(&mut x.data);
    #[cfg(not(uninit))]
    let n = x.data.len;
    #[cfg(uninit)]
    let n = unsafe { core::mem::transmute::<MaybeUninit<u16>, u16>(x.data.spare) };
    *out = n;
    x
}

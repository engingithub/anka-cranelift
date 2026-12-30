#![no_std]

use core::ptr::NonNull;

#[repr(transparent)]
pub struct Bucket(NonNull<u8>);

#[inline(never)]
fn bucket(p: Bucket) -> Bucket {
    p
}

#[inline(never)]
fn index(found: bool) -> Option<usize> {
    if found { Some(3) } else { None }
}

#[unsafe(no_mangle)]
pub fn lookup(p: Bucket, found: bool) -> Option<Bucket> {
    find(p, found, ())
}

#[inline(never)]
// The generic argument keeps a common return block after monomorphization.
fn find<T>(p: Bucket, found: bool, _value: T) -> Option<Bucket> {
    match index(found) {
        Some(_) => Some(bucket(p)),
        None => None,
    }
}

#[cfg(integer)]
#[unsafe(no_mangle)]
pub unsafe fn invalid(p: Bucket, found: bool, bits: usize) -> Option<Bucket> {
    mixed(p, found, bits, ())
}

#[cfg(integer)]
#[inline(never)]
fn mixed<T>(p: Bucket, found: bool, bits: usize, _value: T) -> Option<Bucket> {
    match index(found) {
        Some(_) => Some(bucket(p)),
        None => unsafe { core::mem::transmute::<usize, Option<Bucket>>(bits) },
    }
}

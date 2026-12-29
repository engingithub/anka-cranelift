#![no_std]

use core::ptr::NonNull;

#[repr(transparent)]
pub struct Error(NonNull<u8>);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn check(_e: &Error) -> bool {
    true
}

#[unsafe(no_mangle)]
pub fn guard(r: Result<(), Error>) -> usize {
    match r {
        Err(ref e) if check(e) => 42,
        _ => 7,
    }
}

#[cfg(wrong_type)]
#[repr(transparent)]
pub struct Other(NonNull<u8>);

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn mismatch(r: Result<(), Other>) -> usize {
    match r {
        Err(ref e) if check(unsafe { core::mem::transmute::<&Other, &Error>(e) }) => 42,
        _ => 7,
    }
}

#[repr(C)]
pub struct Item(pub usize, pub usize, pub usize);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect(item: &Item) -> bool {
    item.1 == 53
}

#[unsafe(no_mangle)]
pub fn direct(item: &Item) -> usize {
    match item {
        x if inspect(x) => 11,
        _ => 13,
    }
}

#![no_std]

use core::ptr::NonNull;

#[repr(C)]
pub struct Item {
    ptr: NonNull<u8>,
    n: usize,
    tail: usize,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect(x: &&Item) -> usize {
    x.n
}

#[unsafe(no_mangle)]
pub fn relay(x: &Item) -> usize {
    inspect(&x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect_mut(x: &mut &mut Item) -> usize {
    x.tail
}

#[unsafe(no_mangle)]
pub fn relay_mut(mut x: &mut Item) -> usize {
    inspect_mut(&mut x)
}

#[cfg(wrong_type)]
#[repr(C)]
pub struct Other(NonNull<u8>, usize, usize);

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn mismatch(mut x: &mut Other) -> usize {
    inspect_mut(unsafe { core::mem::transmute::<&mut &mut Other, &mut &mut Item>(&mut x) })
}

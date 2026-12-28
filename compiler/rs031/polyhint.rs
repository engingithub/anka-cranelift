#![no_std]
use core::mem::MaybeUninit;

#[repr(C)]
pub struct Iter<T: ?Sized> {
    start: usize,
    end: usize,
    data: T,
}

type Tail = Iter<[MaybeUninit<char>]>;

#[unsafe(no_mangle)]
#[inline(never)]
pub fn borrow(iter: &Iter<[MaybeUninit<char>; 3]>) -> &Tail {
    iter
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn remaining(iter: &Tail) -> usize {
    iter.end - iter.start
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn hint(iter: &Tail) -> (usize, Option<usize>) {
    let n = remaining(iter);
    (n, Some(n))
}

#[unsafe(no_mangle)]
pub fn exercise(iter: &Iter<[MaybeUninit<char>; 3]>) -> usize {
    let view = borrow(iter);
    let (lo, hi) = hint(view);
    match hi {
        Some(n) => view.data.len() * 100 + lo * 10 + n,
        None => 0,
    }
}

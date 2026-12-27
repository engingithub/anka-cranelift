#![no_std]
use core::{
    iter::{Fuse, Map},
    slice::Iter,
};

#[inline(never)]
fn relay<I>(it: Option<I>) -> Option<I> {
    it
}

#[inline(never)]
fn choose<'a>(it: Iter<'a, u16>, take: bool) -> Option<Iter<'a, u16>> {
    if take { Some(it) } else { None }
}

#[unsafe(no_mangle)]
pub fn inspect(it: Iter<'_, u16>, take: bool) -> usize {
    match relay(choose(it, take)) {
        Some(it) => it.as_slice().len() + 1,
        None => 0,
    }
}

#[inline(never)]
fn wrap<I, F>(it: Map<I, F>) -> Fuse<Map<I, F>>
where
    Map<I, F>: Iterator,
{
    it.fuse()
}

#[inline(never)]
fn forward<I>(it: Fuse<I>) -> Fuse<I> {
    it
}

#[unsafe(no_mangle)]
pub fn mapped(it: Iter<'_, u16>) -> usize {
    let i = it.map(|v| *v);
    forward(wrap(i)).len()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn outer(i: Option<Fuse<Iter<'_, u16>>>) -> Option<Fuse<Iter<'_, u16>>> {
    i
}

#[unsafe(no_mangle)]
pub fn nested(it: Iter<'_, u16>, take: bool) -> usize {
    let opt = if take { Some(it.fuse()) } else { None };
    match outer(opt) {
        Some(i) => i.len() + 1,
        None => 0,
    }
}

#[inline(never)]
fn choose_map<I, F>(it: Map<I, F>, take: bool) -> Option<Map<I, F>> {
    if take { Some(it) } else { None }
}

#[unsafe(no_mangle)]
pub fn optional_map(it: Iter<'_, u16>, take: bool) -> usize {
    match relay(choose_map(it.map(|x| *x), take)) {
        Some(it) => forward(wrap(it)).len() + 1,
        None => 0,
    }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose_mut(
    it: core::slice::IterMut<'_, u16>,
    take: bool,
) -> Option<core::slice::IterMut<'_, u16>> {
    if take { Some(it) } else { None }
}

#[unsafe(no_mangle)]
pub fn mutable(it: core::slice::IterMut<'_, u16>, take: bool) -> usize {
    match relay(choose_mut(it, take)) {
        Some(it) => it.len() + 1,
        None => 0,
    }
}

// Match the two 20-byte escape states after FlattenCompat's cursor.
#[repr(C)]
pub struct States<'a> {
    iter: Option<Iter<'a, u8>>,
    front: [u32; 5],
    back: [u32; 5],
}

#[inline(never)]
fn back_state(x: u32) -> [u32; 5] {
    [6, 7, 8, 9, x]
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn states(it: Iter<'_, u8>, x: u32) -> States<'_> {
    let front = [x, 2, 3, 4, 5];
    let back = back_state(x);
    States {
        iter: Some(it),
        front,
        back,
    }
}

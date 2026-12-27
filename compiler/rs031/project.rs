#![no_std]
use core::{
    iter::{Enumerate, Take},
    slice::Iter,
};
#[unsafe(no_mangle)]
pub fn step<'a>(it: &mut Take<Enumerate<Iter<'a, u8>>>) -> Option<(usize, &'a u8)> {
    it.next()
}
type Counter<'a> = Enumerate<Iter<'a, u8>>;
#[repr(C)]
pub struct Duo<'a> {
    pub left: Counter<'a>,
    pub guard: usize,
    pub right: Counter<'a>,
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pair(a: &mut Counter<'_>, b: &mut Counter<'_>) -> usize {
    let x = match a.next() {
        Some((i, v)) => i * 256 + *v as usize,
        None => 0,
    };
    let y = match b.next() {
        Some((i, v)) => i * 256 + *v as usize,
        None => 0,
    };
    x * 65536 + y
}
#[unsafe(no_mangle)]
pub fn advance(d: &mut Duo<'_>) -> usize {
    pair(&mut d.left, &mut d.right)
}

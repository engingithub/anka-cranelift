#![no_std]
use core::mem::MaybeUninit;
type Item = MaybeUninit<(f64, f64)>;
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn element(s: *const [Item], n: usize) -> *const Item {
    unsafe { (s as *const Item).add(n) }
}
#[unsafe(no_mangle)]
pub unsafe fn forward(s: *const [Item], n: usize) -> *const Item {
    unsafe { element(s, n) }
}
#[repr(C)]
pub struct Inner<'a> {
    pub text: &'a str,
    pub x: usize,
    pub y: u64,
    pub z: u64,
    pub w: u64,
}
#[repr(C)]
pub struct Outer<'a> {
    pub flag: u64,
    pub inner: Inner<'a>,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn make(s: &str, x: usize) -> Inner<'_> {
    Inner {
        text: s,
        x,
        y: 1,
        z: 2,
        w: 3,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn nest(s: &str, x: usize) -> Outer<'_> {
    Outer {
        inner: make(s, x),
        flag: 7,
    }
}
#[unsafe(no_mangle)]
pub fn inspect(s: &str, x: usize) -> usize {
    let outer = nest(s, x);
    let first = if outer.inner.text.is_empty() {
        0
    } else {
        unsafe { *outer.inner.text.as_bytes().get_unchecked(0) }
    };
    (first as usize)
        .wrapping_add(outer.inner.text.len())
        .wrapping_add(outer.inner.x)
        .wrapping_add(outer.flag as usize)
}
pub struct Borrow<'a> {
    pub r: &'a u64,
    pub n: u64,
    pub v: u64,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn borrow(x: &u64) -> Borrow<'_> {
    Borrow { r: x, n: 5, v: 6 }
}
#[unsafe(no_mangle)]
pub fn read(x: &u64) -> u64 {
    let b = borrow(x);
    (*b.r).wrapping_add(b.n).wrapping_add(b.v)
}

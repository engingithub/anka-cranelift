#![no_std]
#![feature(ascii_char)]
use core::ascii::Char;

#[unsafe(no_mangle)]
#[inline(never)]
pub fn one(x: &Char) -> &[Char; 1] {
    core::array::from_ref(x)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn view(x: &Char) -> &[Char] {
    one(x)
}
#[unsafe(no_mangle)]
pub fn ascii(x: &Char) -> u8 {
    unsafe { *view(x).get_unchecked(0) as u8 }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn as_array(x: &mut [u16; 3]) -> &mut [u16; 3] {
    x
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn replace(s: &mut [u16], i: usize) -> u16 {
    if i >= s.len() {
        return 0;
    }
    unsafe {
        let p = s.get_unchecked_mut(i);
        let old = *p;
        *p = 77;
        old
    }
}
#[unsafe(no_mangle)]
pub fn mutate(x: &mut [u16; 3], i: usize) -> u16 {
    replace(as_array(x), i)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn fetch(s: &[u64], i: usize) -> u64 {
    if i >= s.len() {
        return 0;
    }
    unsafe { *s.get_unchecked(i) }
}
#[unsafe(no_mangle)]
pub fn limb(a: [u64; 4], i: usize) -> u64 {
    fetch(&a, i)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn single(x: &u32) -> &[u32; 1] {
    core::array::from_ref(x)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn first(x: &[u32]) -> u32 {
    unsafe { *x.get_unchecked(0) }
}
#[unsafe(no_mangle)]
pub fn read(x: u32) -> u32 {
    first(single(&x))
}
#[unsafe(no_mangle)]
pub fn prefix(a: &[u16; 3], n: usize) -> *const [u16] {
    core::ptr::slice_from_raw_parts(a.as_ptr(), n)
}
#[unsafe(no_mangle)]
pub fn promoted(i: usize) -> u64 {
    fetch(&[2, 7, 11, 19], i)
}

#[unsafe(no_mangle)]
pub fn identity(x: &[f64; 1]) -> &[f64; 1] {
    x
}

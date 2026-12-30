#![no_std]
#[repr(C)]
pub struct Entry {
    pub link: *const Entry,
    pub count: usize,
}
#[unsafe(no_mangle)]
pub fn raw_shared(p: *const Entry, n: usize) -> usize {
    core::ptr::slice_from_raw_parts(p, n).len()
}
#[unsafe(no_mangle)]
pub fn raw_mut(p: *mut Entry, n: usize) -> usize {
    core::ptr::slice_from_raw_parts_mut(p, n).len()
}
#[unsafe(no_mangle)]
pub fn raw_pair(p: *const Entry, n: usize) -> *const [Entry] {
    core::ptr::slice_from_raw_parts(p, n)
}

#[repr(transparent)]
pub struct Name([u8]);

#[repr(C, u8)]
pub enum Parts<'a> {
    Empty,
    One(&'a Name),
    Two(&'a Name, &'a Name),
    Other(&'a [u8]),
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn part_len(name: &Name) -> usize {
    name.0.len()
}

#[unsafe(no_mangle)]
pub fn prefix_size(parts: &Parts<'_>) -> usize {
    match parts {
        Parts::One(x) => part_len(x),
        Parts::Two(x, y) => part_len(x).wrapping_add(part_len(y)),
        _ => 0,
    }
}

#[repr(C, u8)]
pub enum Element<'a> {
    Empty,
    Name(&'a [u8]),
    Pair(&'a [u8], &'a [u8], &'a [u8]),
}

#[unsafe(no_mangle)]
pub unsafe fn distance_demo(end: *const Element<'_>, origin: *const Element<'_>) -> usize {
    unsafe { end.offset_from_unsigned(origin) }
}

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

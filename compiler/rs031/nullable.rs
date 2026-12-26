#![no_std]
#![feature(set_ptr_value, ptr_metadata)]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn rebuild(data: *mut u8, meta: *const [u8]) -> *mut [u8] {
    data.with_metadata_of(meta)
}
#[unsafe(no_mangle)]
pub fn relay(data: *mut u8, meta: *const [u8]) -> *mut [u8] {
    let len = rebuild(data, meta).len();
    join(data as *mut (), len)
}
// Preserve the same erased data argument as the out-of-line core helper.
#[unsafe(no_mangle)]
#[inline(never)]
pub fn join(data: *mut (), len: usize) -> *mut [u8] {
    core::ptr::from_raw_parts_mut::<[u8]>(data, len)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn at(i: usize, s: &[f64]) -> Option<&f64> {
    s.get(i)
}
#[unsafe(no_mangle)]
pub fn inspect(i: usize, s: &[f64]) -> u64 {
    match at(i, s) {
        Some(x) => x.to_bits(),
        None => u64::MAX,
    }
}
#[unsafe(no_mangle)]
pub fn words(s: &[u16]) -> &[u16] {
    s
}
#[unsafe(no_mangle)]
pub fn raw(p: *const u32) -> *const u32 {
    p
}
#[unsafe(no_mangle)]
pub fn read_word(s: &[u16], i: usize) -> u16 {
    if i < s.len() {
        unsafe { *s.get_unchecked(i) }
    } else {
        0
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(x: &u32, b: bool) -> Option<&u32> {
    if b { Some(x) } else { None }
}
#[unsafe(no_mangle)]
pub fn check(x: &u32, b: bool) -> u32 {
    match choose(x, b) {
        Some(y) => *y,
        None => 11,
    }
}

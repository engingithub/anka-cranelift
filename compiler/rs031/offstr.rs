#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn distance<'a>(end: *mut &'a str, origin: *const &'a str) -> usize {
    unsafe { end.offset_from_unsigned(origin) }
}
#[unsafe(no_mangle)]
pub unsafe fn forward<'a>(end: *mut &'a str, origin: *const &'a str) -> usize {
    unsafe { distance(end, origin) }
}
#[unsafe(no_mangle)]
pub unsafe fn from_table(t: *mut [&str], i: usize, j: usize) -> usize {
    let p = t as *mut &str;
    unsafe { distance(p.add(i), p.add(j)) }
}

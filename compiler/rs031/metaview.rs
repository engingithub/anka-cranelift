#![no_std]
#![feature(set_ptr_value)]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn recover(data: *mut u8, donor: *const usize) -> *mut usize {
    data.with_metadata_of(donor)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn shared(data: *const u8, donor: *const usize) -> *const usize {
    data.with_metadata_of(donor)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn add(p: *mut u8, n: usize) -> *mut u8 {
    p.wrapping_add(n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn byte(p: *mut usize) -> *mut u8 {
    p.cast()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn readbyte(p: *const usize) -> *const u8 {
    p.cast()
}
#[unsafe(no_mangle)]
pub unsafe fn update(data: &mut [u8], donor: &[usize], n: usize) -> u8 {
    let base = data.as_mut_ptr();
    let typed = recover(add(base, n), donor.as_ptr());
    let p = byte(typed);
    unsafe {
        *p = 55;
        *p
    }
}
#[unsafe(no_mangle)]
pub unsafe fn back(data: &mut [u8], donor: &[usize], n: usize) -> u8 {
    let typed = recover(add(data.as_mut_ptr(), n), donor.as_ptr());
    let p = add(byte(typed), 1usize.wrapping_sub(n));
    unsafe { *p }
}
#[unsafe(no_mangle)]
pub unsafe fn read(data: &[u8], donor: &[usize], _: usize) -> u8 {
    unsafe { *readbyte(shared(data.as_ptr(), donor.as_ptr())) }
}

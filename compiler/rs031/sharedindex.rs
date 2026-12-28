#![no_std]
#![feature(trusted_random_access)]
use core::slice::Iter;
#[unsafe(no_mangle)]
pub unsafe fn byte(it: &mut Iter<'_, u8>, index: usize) -> u8 {
    unsafe { *it.__iterator_get_unchecked(index) }
}
#[unsafe(no_mangle)]
pub unsafe fn word(it: &mut Iter<'_, u32>, index: usize) -> u32 {
    unsafe { *it.__iterator_get_unchecked(index) }
}

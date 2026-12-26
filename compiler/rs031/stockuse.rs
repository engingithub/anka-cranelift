#![no_std]
extern crate stock;
#[unsafe(no_mangle)]
pub unsafe fn lookup(i: usize) -> u64 {
    unsafe { *stock::WORDS.as_ptr().add(i) as u64 + *stock::OTHER.as_ptr().add(i & 1) as u64 }
}

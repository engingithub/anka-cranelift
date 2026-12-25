#![no_std]
#[unsafe(no_mangle)]
pub fn main() -> u64 {
    unsafe { core::ptr::read_volatile(b"anka".as_ptr()) as u64 }
}

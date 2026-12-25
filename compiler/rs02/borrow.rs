#![no_std]

#[unsafe(no_mangle)]
pub fn main(value: u64) -> u64 {
    let borrowed = &value;
    let _ = unsafe { read(borrowed) };
    *borrowed
}
unsafe extern "Rust" {
    fn read(value: &u64) -> u64;
}

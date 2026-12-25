#![no_std]
unsafe extern "Rust" {
    #[track_caller]
    fn inspect(n: u32);
}
#[unsafe(no_mangle)]
pub fn locate(n: u32) -> u32 {
    unsafe { inspect(n) };
    n
}

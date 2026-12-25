#![no_std]
#[cfg(rust_pair)]
type Word = i64;
#[cfg(not(rust_pair))]
type Word = i32;
unsafe extern "C" {
    fn bump(x: Word) -> Word;
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_call(x: Word) -> Word {
    unsafe { bump(x) }
}

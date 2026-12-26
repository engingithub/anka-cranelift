#![no_std]
#[unsafe(no_mangle)]
pub static WORDS: [u16; 128] = {
    let mut a = [17; 128];
    a[127] = 1234;
    a
};
pub static OTHER: [u8; 2] = [11, 12];

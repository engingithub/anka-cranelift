#![no_std]

#[unsafe(no_mangle)]
pub fn check(n: u32) {
    let text = if n == 0 { "" } else { "a\0é" };
    panic!("value {}", text)
}

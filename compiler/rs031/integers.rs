#![no_std]

#[unsafe(no_mangle)]
pub fn sign8(x: i8) -> isize {
    x as isize
}
#[unsafe(no_mangle)]
pub fn wide16(x: u16) -> usize {
    x as usize
}
#[unsafe(no_mangle)]
pub fn narrow32(x: u64) -> i32 {
    x as i32
}
#[unsafe(no_mangle)]
pub fn change(x: i64) -> u8 {
    x as i16 as i8 as u8
}
#[unsafe(no_mangle)]
pub fn sign16(x: i16) -> i32 {
    x as i32
}
#[unsafe(no_mangle)]
pub fn word(x: u32) -> u64 {
    x as u64
}
#[unsafe(no_mangle)]
pub fn boolean(x: bool) -> bool {
    x
}
#[unsafe(no_mangle)]
pub fn character(x: char) -> u32 {
    x as u32
}
#[unsafe(no_mangle)]
pub fn convert(x: i32) -> u16 {
    x as u16
}
#[unsafe(no_mangle)]
pub fn reverse(x: u8) -> i8 {
    x as i8
}

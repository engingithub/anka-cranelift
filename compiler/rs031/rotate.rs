#![no_std]
pub fn rotate(x: i8, by: u32) -> i8 {
    x.rotate_left(by)
}

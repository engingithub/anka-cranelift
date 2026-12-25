#![no_std]
#[inline(never)]
pub fn width<T>() -> usize {
    core::mem::size_of::<T>()
}
pub fn byte_width() -> usize {
    width::<i8>()
}

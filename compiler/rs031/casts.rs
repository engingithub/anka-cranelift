#![no_std]
pub struct Wrapper<T>(pub T);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn bound(x: core::ops::RangeTo<usize>) -> core::ops::RangeTo<usize> {
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn signed_wrapper(x: Wrapper<Wrapper<i16>>) -> Wrapper<Wrapper<i16>> {
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn float_wrapper(x: Wrapper<f32>) -> Wrapper<f32> {
    x
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pack_pair(a: u16, b: u16) -> Option<(u16, u16)> {
    Some((a, b))
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn take_pair(x: Option<(u16, u16)>) -> u32 {
    match x {
        Some((a, b)) => (a as u32) << 16 | b as u32,
        None => 0,
    }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pass_pair(a: u16, b: u16) -> u32 {
    take_pair(pack_pair(a, b))
}
macro_rules! array {
    ($name:ident,$n:literal) => {
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $name(x: [u8; $n]) -> [u8; $n] {
            x
        }
    };
}
array!(array3, 3);
array!(array5, 5);
array!(array6, 6);
array!(array7, 7);
#[unsafe(no_mangle)]
pub fn send3(a: u8, b: u8, c: u8) -> [u8; 3] {
    array3([a, b, c])
}

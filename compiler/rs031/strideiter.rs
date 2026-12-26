#![no_std]
use core::{iter::Enumerate, slice::Iter};
macro_rules! probe {
    ($id:ident,$inspect:ident,$elem:ty) => {
        #[unsafe(no_mangle)]
        #[inline(never)]
        pub fn $id(i: Iter<'_, $elem>) -> Iter<'_, $elem> {
            i
        }
        #[unsafe(no_mangle)]
        pub fn $inspect(i: Iter<'_, $elem>) -> usize {
            $id(i).as_slice().len()
        }
    };
}
probe!(bytes, len1, u8);
probe!(halves, len2, u16);
probe!(triples, len3, [u8; 3]);
probe!(words, len4, u32);
probe!(doubles, len8, u64);
probe!(quads, len16, u128);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn enumerate(i: Iter<'_, u32>) -> Enumerate<Iter<'_, u32>> {
    i.enumerate()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn again(i: Enumerate<Iter<'_, u32>>) -> Enumerate<Iter<'_, u32>> {
    i
}
#[unsafe(no_mangle)]
pub fn relay(i: Iter<'_, u32>) -> Enumerate<Iter<'_, u32>> {
    again(enumerate(i))
}
#[unsafe(no_mangle)]
pub unsafe fn get(i: Iter<'_, u32>, j: usize) -> u32 {
    unsafe { *words(i).as_slice().get_unchecked(j) }
}

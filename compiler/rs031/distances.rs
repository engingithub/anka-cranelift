#![no_std]
macro_rules! distance {
    ($name:ident,$ty:ty) => {
        #[unsafe(no_mangle)]
        #[inline(never)]
        pub unsafe fn $name(end: *const $ty, origin: *const $ty) -> usize {
            unsafe { end.offset_from_unsigned(origin) }
        }
    };
}
distance!(bytes, u8);
distance!(halves, u16);
distance!(triples, [u8; 3]);
distance!(words, u32);
distance!(doubles, u64);
distance!(quads, u128);
#[unsafe(no_mangle)]
pub unsafe fn indexed(s: &[u32], i: usize, j: usize) -> usize {
    unsafe { words(s.as_ptr().add(i), s.as_ptr().add(j)) }
}

#![no_std]
pub struct Block {
    pub size: usize,
    pub base: [u32; 40],
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn relay<'a>(x: &'a mut Block, _: &[u32]) -> &'a mut Block {
    x
}
#[unsafe(no_mangle)]
pub fn update(x: &mut Block, y: &[u32]) -> u64 {
    relay(x, y).base[39] = 99;
    x.base[39] as u64
}

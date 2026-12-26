#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn step(r: &mut core::ops::Range<u32>) -> Option<u32> {
    r.next()
}
#[unsafe(no_mangle)]
pub fn next_range(x: u32, y: u32) -> u64 {
    let mut r = x..y;
    let ret = step(&mut r);
    ((r.start as u64) << 32) | (ret.unwrap_or(u32::MAX) as u64)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn swap_pair(x: &mut [u32; 2]) -> u32 {
    let old = x[0];
    x[0] = x[1];
    x[1] = old;
    x[1]
}
#[unsafe(no_mangle)]
pub fn swapped(x: u32, y: u32) -> u64 {
    let mut pair = [x, y];
    let old = swap_pair(&mut pair);
    ((pair[0] as u64) << 32) | old as u64
}

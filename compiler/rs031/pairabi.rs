#![no_std]

pub struct Block(pub [u32; 4]);

#[unsafe(no_mangle)]
#[inline(never)]
pub fn split(b: &mut Block, n: u32) -> (&mut Block, u32) {
    (b, n)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn apply(pair: (&mut Block, u32)) -> u32 {
    pair.0.0[2] = pair.1;
    pair.0.0[0]
}
#[unsafe(no_mangle)]
pub fn relay(x: u32) -> u32 {
    let mut b = Block([7, 8, 9, 10]);
    let n = apply(split(&mut b, x));
    n.wrapping_add(b.0[2])
}

#[repr(C)]
pub struct Reverse<'a>(i16, &'a u64);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn reverse(n: i16, b: &u64) -> Reverse<'_> {
    Reverse(n, b)
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn readback(p: Reverse<'_>) -> u64 {
    (*p.1).wrapping_add(p.0 as u64)
}
#[unsafe(no_mangle)]
pub fn shared(x: u64) -> u64 {
    readback(reverse(-3, &x))
}

#[unsafe(no_mangle)]
pub fn words(x: u64, y: u64) -> u64 {
    let val = ((y as u128) << 64) | x as u128;
    // All bit patterns are valid and the target is little endian.
    let [a, b, c, d]: [u32; 4] = unsafe { core::mem::transmute(val) };
    let swapped: u128 = unsafe { core::mem::transmute([c, b, a, d]) };
    (swapped as u64).wrapping_sub((swapped >> 64) as u64)
}

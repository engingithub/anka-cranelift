#![no_std]
#[repr(C)]
pub struct Pair(pub u64, pub u64);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn equal(a: &&Pair, b: &&Pair) -> bool {
    a.1 == b.1
}
#[unsafe(no_mangle)]
pub fn both(a: &Pair, b: &Pair) -> bool {
    equal(&a, &b)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn consume(key: usize) -> usize {
    key & 15
}
#[unsafe(no_mangle)]
pub fn residue(x: &Pair) -> usize {
    consume(x as *const Pair as usize)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn count(s: &[&str]) -> usize {
    s.len()
}
#[unsafe(no_mangle)]
pub fn singleton(s: &str) -> usize {
    count(&[s])
}

#[repr(C, align(64))]
pub struct Block([u64; 8]);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn make() -> Block {
    Block([19, 23, 29, 31, 37, 41, 43, 47])
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn use_block(b: Block) -> u64 {
    b.0[7]
}
#[unsafe(no_mangle)]
pub fn aligned() -> u64 {
    use_block(make())
}

#[cfg(bad)]
#[unsafe(no_mangle)]
pub unsafe fn forged(raw: &[u128]) -> usize {
    count(unsafe { core::mem::transmute(raw) })
}

#[repr(C)]
pub struct Large(u64, u64, u64);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn expand(key: usize) -> Large {
    Large(19, 23, (key & 15) as u64)
}

#[unsafe(no_mangle)]
pub fn indirect(x: &Pair) -> u64 {
    expand(x as *const Pair as usize).2
}

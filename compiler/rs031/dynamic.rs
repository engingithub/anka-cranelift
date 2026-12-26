#![no_std]
pub struct Value(pub u32);
impl core::fmt::Display for Value {
    fn fmt(&self, _: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 == 73 {
            Ok(())
        } else {
            Err(core::fmt::Error)
        }
    }
}
#[unsafe(no_mangle)]
pub fn check(x: u32) {
    panic!("value {} {}", Value(x), Value(x))
}
#[repr(C)]
pub struct Pair(pub u64, pub u64);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn read_pair(p: &Pair) -> u64 {
    p.0 ^ p.1
}
#[unsafe(no_mangle)]
pub fn call_pair(x: u64, y: u64) -> u64 {
    read_pair(&Pair(x, y))
}

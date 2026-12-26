#![no_std]
use core::any::TypeId;
#[unsafe(no_mangle)]
#[inline(never)]
pub fn integer_id() -> TypeId {
    TypeId::of::<u64>()
}
#[unsafe(no_mangle)]
pub fn float_id() -> TypeId {
    TypeId::of::<f64>()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn at(i: usize, s: &mut [f64]) -> Option<&mut f64> {
    s.get_mut(i)
}
#[unsafe(no_mangle)]
pub fn update(i: usize, s: &mut [f64]) -> u64 {
    match at(i, s) {
        Some(x) => {
            let old = x.to_bits();
            *x = f64::from_bits(42);
            old
        }
        None => u64::MAX,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn pass(s: &mut [u16]) -> &mut [u16] {
    s
}
#[unsafe(no_mangle)]
pub fn direct(s: &mut [u16], i: usize) -> u16 {
    let s = pass(s);
    if i >= s.len() {
        return 0;
    }
    unsafe {
        let x = s.get_unchecked_mut(i);
        let old = *x;
        *x = 77;
        old
    }
}

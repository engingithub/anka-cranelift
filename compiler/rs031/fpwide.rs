#![no_std]
// Transport only. Distinct halves expose register swaps and truncation.
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn pack(x: f64) -> u128 {
    let bits = x.to_bits();
    (u128::from(!bits) << 64) | u128::from(bits)
}
#[unsafe(no_mangle)]
pub fn via(bits: u64) -> u128 {
    pack(f64::from_bits(bits))
}

#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn convert(x: f64) -> u128 {
    x as u128
}
#[unsafe(no_mangle)]
pub fn converted(bits: u64) -> u128 {
    convert(f64::from_bits(bits))
}

#![no_std]
pub struct Flags<T>(T);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn change(f: &mut Flags<u8>, on: bool) {
    if on {
        f.0 |= 4;
    } else {
        f.0 &= !4;
    }
}
#[unsafe(no_mangle)]
pub fn update(x: u8, on: bool) -> u8 {
    let mut f = Flags(x);
    change(&mut f, on);
    f.0
}
#[unsafe(no_mangle)]
pub fn power(x: u64, e: u32) -> Option<u64> {
    x.checked_pow(e)
}

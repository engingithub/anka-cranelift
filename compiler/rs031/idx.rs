#![no_std]
#[unsafe(no_mangle)]
pub fn indexed(x: &[u8], n: usize) -> u64 {
    if n < x.len() { x[n] as u64 } else { 256 }
}
#[unsafe(no_mangle)]
pub unsafe fn raw(x: &[u8], n: usize) -> u64 {
    unsafe { *x.as_ptr().add(n) as u64 }
}
#[unsafe(no_mangle)]
pub unsafe fn backwards(x: &[u8], n: usize) -> u64 {
    unsafe { *x.as_ptr().add(n).sub(1) as u64 }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn tail(x: &[u8]) -> &[u8] {
    match x {
        [_, rest @ ..] => rest,
        _ => x,
    }
}
#[unsafe(no_mangle)]
pub fn second(x: &[u8]) -> u64 {
    let s = tail(x);
    if s.is_empty() {
        256
    } else {
        unsafe { *s.as_ptr() as u64 }
    }
}
#[inline(never)]
pub extern "C" fn internal_mangled_floating_point_helper_with_a_name_much_longer_than_aom_allows(
    x: f64,
) -> f64 {
    -x
}
#[unsafe(export_name = "visible_c")]
pub extern "C" fn exported(x: f64) -> f64 {
    internal_mangled_floating_point_helper_with_a_name_much_longer_than_aom_allows(x)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn width(x: &[u8]) -> usize {
    x.len()
}
#[unsafe(no_mangle)]
pub fn forward(x: &[u8]) -> usize {
    let s = match x {
        [_, rest @ ..] => rest,
        _ => x,
    };
    width(s)
}

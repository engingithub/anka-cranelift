#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn make(s: &str) -> core::str::Chars<'_> {
    s.chars()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn take(c: core::str::Chars<'_>) -> usize {
    let s = c.as_str();
    if s.is_empty() {
        0
    } else {
        s.len() * 256 + usize::from(unsafe { *s.as_ptr() })
    }
}
#[unsafe(no_mangle)]
pub fn runchars(x: u8) -> usize {
    let b = [x & 127, 0xc3, 0xa9];
    let s = unsafe {
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(
            b.as_ptr(),
            3 * usize::from(x != 0),
        ))
    };
    take(make(s))
}
#[derive(Clone, Copy)]
pub struct Words(pub [u64; 4]);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn combine(mut x: Words, y: Words) -> Words {
    x.0[0] |= y.0[0];
    x.0[1] |= y.0[1];
    x.0[2] |= y.0[2];
    x.0[3] |= y.0[3];
    x
}
#[unsafe(no_mangle)]
pub fn runwords(x: u64, y: u64) -> u64 {
    let a = Words([x, 2, 4, 8]);
    let b = Words([y, 4, 8, 16]);
    let c = combine(a, b);
    a.0[0] + c.0[0] * 2 + c.0[1] * 4 + c.0[2] * 8 + c.0[3] * 16
}

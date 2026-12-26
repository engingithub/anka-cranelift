#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn cursor(s: &mut str) -> *mut u8 {
    s.as_mut_ptr()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn pass(s: &mut str) -> &mut str {
    s
}
#[unsafe(no_mangle)]
pub fn edit(x: u8) -> u64 {
    let mut b = [b'a', 0xc3, 0xa9, b'z'];
    let n = 4 * usize::from(x != 0);
    // Both prefixes are valid UTF-8. Only the final ASCII byte changes.
    let s = unsafe {
        core::str::from_utf8_unchecked_mut(core::slice::from_raw_parts_mut(b.as_mut_ptr(), n))
    };
    let p = cursor(pass(s));
    if x != 0 {
        unsafe {
            *p.add(3) = x & 127;
        }
    }
    u32::from_le_bytes(b) as u64
}
#[unsafe(no_mangle)]
pub fn complement(x: u128) -> u128 {
    !x
}
#[unsafe(no_mangle)]
pub fn signed(x: i128) -> i128 {
    !x
}

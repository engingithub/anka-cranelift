#![no_std]
use core::str::Utf8Error;

// Use rustc's own representation of an invalid UTF-8 sequence.
#[allow(invalid_from_utf8)]
const INVALID: Utf8Error = match core::str::from_utf8(&[65, 66, 255]) {
    Err(e) => e,
    Ok(_) => panic!(),
};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(s: &mut str, n: usize) -> Result<&mut str, Utf8Error> {
    if n == 0 { Ok(s) } else { Err(INVALID) }
}
#[unsafe(no_mangle)]
pub fn inspect(x: u8, n: usize) -> usize {
    let mut b = [x & 127, 65, 66];
    // Masking leaves an ASCII-only buffer.
    let s = unsafe { core::str::from_utf8_unchecked_mut(&mut b) };
    match choose(s, n) {
        Ok(s) => {
            unsafe { *s.as_mut_ptr() = 90 };
            s.len() + b[0] as usize
        }
        Err(e) => e.valid_up_to(),
    }
}

#![no_std]
use core::ffi::{CStr, FromBytesUntilNulError};
const ERR: FromBytesUntilNulError = match CStr::from_bytes_until_nul(b"x") {
    Err(e) => e,
    _ => panic!(),
};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(s: &CStr, n: usize) -> Result<&CStr, FromBytesUntilNulError> {
    if n == 0 { Ok(s) } else { Err(ERR) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn relay(s: &CStr, n: usize) -> Result<&CStr, FromBytesUntilNulError> {
    choose(s, n)
}
#[unsafe(no_mangle)]
pub fn inspect(x: u8, n: usize) -> usize {
    let b = [x | 1, 65, 0];
    let s = unsafe { CStr::from_bytes_with_nul_unchecked(&b) };
    match relay(s, n) {
        Ok(s) => {
            let v = s.to_bytes_with_nul();
            v.len() * 256 + unsafe { *v.as_ptr() } as usize
        }
        Err(_) => 0,
    }
}

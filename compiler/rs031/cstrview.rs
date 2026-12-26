#![no_std]
use core::ffi::{CStr, FromBytesWithNulError};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(x: &CStr, n: usize) -> Result<&CStr, FromBytesWithNulError> {
    match n {
        0 => Ok(x),
        1 => Err(FromBytesWithNulError::NotNulTerminated),
        position => Err(FromBytesWithNulError::InteriorNul { position }),
    }
}
#[unsafe(no_mangle)]
pub fn inspect(x: u8, n: usize) -> usize {
    let b = [x | 1, 65, 0];
    // The first two bytes are nonzero and the third is the terminator.
    let s = unsafe { CStr::from_bytes_with_nul_unchecked(&b) };
    match choose(s, n) {
        Ok(s) => {
            let v = s.to_bytes_with_nul();
            // Even an empty C string includes its terminating byte.
            v.len() * 256 + unsafe { *v.as_ptr() } as usize
        }
        Err(FromBytesWithNulError::InteriorNul { position }) => position,
        Err(FromBytesWithNulError::NotNulTerminated) => 0,
    }
}

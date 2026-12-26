#![no_std]
#[unsafe(no_mangle)]
pub fn checked(s: &mut [u8]) -> Result<&mut str, core::str::Utf8Error> {
    core::str::from_utf8_mut(s)
}

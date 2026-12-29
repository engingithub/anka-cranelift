#![no_std]
pub struct Error<'a>(pub &'a str);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pass<'a>(v: Result<&'a u8, Error<'a>>) -> Result<&'a u8, Error<'a>> {
    Ok(v?)
}

#![no_std]
pub struct Error<'a>(pub &'a str);
#[inline(never)]
#[unsafe(no_mangle)]
pub fn pass<'a>(v: Result<&'a u8, Error<'a>>) -> Result<&'a u8, Error<'a>> {
    Ok(v?)
}

pub struct Position<'a> {
    pub file: Option<&'a str>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn missing() -> Result<Option<Position<'static>>, Fault> {
    Ok(None)
}

// The last scalar overlaps the file pointer, but only in the error arm.
#[repr(align(8))]
pub struct Fault(pub u32, pub u32, pub u32);

pub enum Problem {
    Length { ty: &'static str, len: usize },
    Parse { ty: &'static str },
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn bad_length(n: usize) -> Result<&'static str, Problem> {
    Err(Problem::Length { ty: "word", len: n })
}

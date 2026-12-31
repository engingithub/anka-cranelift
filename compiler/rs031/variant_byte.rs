#![no_std]

#[repr(u8)]
pub enum Token<'a> {
    Name(&'a [u8]),
    First(Byte),
    Pair(&'a [u8], &'a [u8]),
    Last(Byte),
}

#[inline(never)]
fn read(x: &&Byte) -> u8 {
    **x as u8
}

#[unsafe(no_mangle)]
pub fn variant_byte(t: &Token<'_>) -> u8 {
    match t {
        Token::First(x) | Token::Last(x) => read(&x),
        _ => 0,
    }
}

#[cfg(not(signed))]
type Byte = u8;
#[cfg(signed)]
type Byte = i8;

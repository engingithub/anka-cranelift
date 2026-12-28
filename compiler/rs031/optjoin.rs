#![no_std]

#[unsafe(no_mangle)]
pub fn choose<'a>(x: Option<&'a u8>, fallback: &'a u8) -> u8 {
    *x.unwrap_or(fallback)
}

#[unsafe(no_mangle)]
pub fn some(x: u8, fallback: u8) -> u8 {
    choose(Some(&x), &fallback)
}

#[unsafe(no_mangle)]
pub fn none(fallback: u8) -> u8 {
    choose(None, &fallback)
}

#[unsafe(no_mangle)]
pub fn null(p: *const ()) -> bool {
    p as usize == 0
}

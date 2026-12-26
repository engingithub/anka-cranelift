#![no_std]
#[unsafe(no_mangle)]
pub fn actual(c: core::str::Utf8Chunk<'_>) -> usize {
    c.valid().len() * 10 + c.invalid().len()
}

pub struct Parts<'a>(&'a str, &'a [u8]);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn inspect(c: Parts<'_>) -> usize {
    if c.0.is_empty() || c.1.is_empty() {
        return 0;
    }
    unsafe {
        c.0.len() * 1000
            + c.1.len() * 100
            + 2 * usize::from(*c.0.as_ptr())
            + usize::from(*c.1.as_ptr())
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn send(a: &str, b: &[u8]) -> usize {
    inspect(Parts(a, b))
}
#[unsafe(no_mangle)]
pub fn check() -> usize {
    send("ab", b"XYZ")
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn three(a: &mut [u8], b: &[u8], c: &[u8]) -> usize {
    if a.len() < 2 || b.is_empty() || c.len() < 2 {
        return 0;
    }
    unsafe {
        *a.as_mut_ptr().add(1) = *b.as_ptr();
        *a.as_mut_ptr() = *c.as_ptr().add(1);
        a.len() * 10000
            + b.len() * 1000
            + c.len() * 100
            + 2 * usize::from(*a.as_ptr())
            + usize::from(*a.as_ptr().add(1))
    }
}
#[unsafe(no_mangle)]
pub fn mixed(x: u8) -> usize {
    let mut a = [x, 0];
    three(&mut a, b"B", b"abc")
}

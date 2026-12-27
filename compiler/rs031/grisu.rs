#![no_std]
use core::mem::MaybeUninit;
#[unsafe(no_mangle)]
pub static POWERS: [(u64, i16, i16); 2] = [(1, -2, 3), (4, 5, -6)];
#[inline(never)]
fn digits(s: &[u8]) -> Option<(&[u8], i16)> {
    if s.len() == 2 { None } else { Some((s, -17)) }
}
#[inline(never)]
fn fallback(s: &[u8]) -> (&[u8], i16) {
    match digits(s) {
        Some(pair) => pair,
        None => (s, 5),
    }
}
#[unsafe(no_mangle)]
pub fn format_digits(s: &[u8]) -> usize {
    let (bytes, exp) = fallback(s);
    let first = match bytes.first() {
        Some(b) => *b as usize,
        None => 0,
    };
    (exp as u16 as usize) * 65536 + bytes.len() * 256 + first
}
#[inline(never)]
fn reserve(s: &mut [MaybeUninit<u8>]) -> Option<&mut [MaybeUninit<u8>]> {
    s.get_mut(1..3)
}
#[unsafe(no_mangle)]
pub fn append(s: &mut [MaybeUninit<u8>]) -> usize {
    match reserve(s) {
        Some(dst) => {
            // SAFETY: reserve returns exactly two writable elements.
            unsafe {
                *dst.get_unchecked_mut(1) = MaybeUninit::new(42);
            }
            dst.len()
        }
        None => 0,
    }
}

#[inline(never)]
fn split(x: usize) -> (usize, i16) {
    (x, (x >> 16) as i16)
}

#[inline(never)]
fn same(a: &i16, b: &i16) -> bool {
    *a == *b
}

#[unsafe(no_mangle)]
pub fn same_exp(x: usize, y: usize) -> bool {
    let a = split(x);
    let b = split(y);
    same(&a.1, &b.1)
}

#[inline(never)]
fn same_word(a: &usize, b: &usize) -> bool {
    *a == *b
}

#[unsafe(no_mangle)]
pub fn same_first(x: usize, y: usize) -> bool {
    let a = split(x);
    same_word(&a.0, &y)
}

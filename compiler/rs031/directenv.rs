#![no_std]
#[inline(never)]
fn once(f: impl FnOnce() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn with_zst(f: impl FnOnce() -> u64, x: u64) -> u64 {
    once(move || f() ^ x)
}
#[inline(never)]
fn separator(f: impl FnOnce() -> u64, sep: char, index: usize) -> u64 {
    once(move || f() ^ sep as u64 ^ index as u64)
}
#[unsafe(no_mangle)]
pub fn direct(x: u64) -> u64 {
    with_zst(|| 31, x)
}
#[unsafe(no_mangle)]
pub fn pair(x: u64) -> u64 {
    separator(|| 9, 'λ', x as usize)
}
#[unsafe(no_mangle)]
pub fn nested(x: u64, k: u64) -> u64 {
    with_zst(move || x, k)
}
#[unsafe(no_mangle)]
pub fn borrowed(x: &u64, k: u64) -> u64 {
    with_zst(move || *x, k)
}
#[unsafe(no_mangle)]
pub fn mutable(x: &mut u64, k: u64) -> u64 {
    with_zst(
        move || {
            *x += 3;
            *x
        },
        k,
    )
}
#[inline(never)]
fn wrap(f: impl FnOnce() -> u64, y: &mut u64, k: u64) -> u64 {
    once(move || {
        *y = f() ^ k;
        *y
    })
}
#[unsafe(no_mangle)]
pub fn indirect(x: &u64, y: &mut u64, k: u64) -> u64 {
    wrap(move || *x, y, k)
}
#[inline(never)]
fn check(f: &impl Fn() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn shared(f: impl Fn() -> u64, x: &u64) -> u64 {
    check(&move || f() ^ *x)
}
#[unsafe(no_mangle)]
pub fn shared_zst(x: &u64) -> u64 {
    shared(|| 19, x)
}
#[inline(never)]
fn count(f: impl FnOnce() -> u64, x: &[u8]) -> u64 {
    once(move || f() + x.len() as u64)
}
#[unsafe(no_mangle)]
pub fn fat(x: &[u8]) -> u64 {
    count(|| 4, x)
}

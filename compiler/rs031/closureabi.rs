#![no_std]
#[inline(never)]
fn once(f: impl FnOnce() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn shared(f: &impl Fn() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn twice(f: &mut impl FnMut() -> u64) -> u64 {
    f();
    f()
}
#[unsafe(no_mangle)]
pub fn plain(x: u32, max: Option<usize>, allow: bool) -> u64 {
    once(move || {
        if allow {
            x as u64 + max.unwrap_or(5) as u64
        } else {
            17
        }
    })
}
#[unsafe(no_mangle)]
pub fn owned(x: &u64, y: &mut u64, k: u64) -> u64 {
    once(move || {
        *y = *x ^ k;
        *y
    })
}
#[unsafe(no_mangle)]
pub fn view(x: &u64, y: &u64, k: u64) -> u64 {
    shared(&move || *x ^ *y ^ k)
}
#[unsafe(no_mangle)]
pub fn change(x: &u64, y: &mut u64, mut k: u64) -> u64 {
    twice(&mut move || {
        k += 1;
        *y += *x + k;
        *y
    })
}
#[unsafe(no_mangle)]
pub fn local(mut x: u64, y: u64) -> u64 {
    twice(&mut || {
        x += y;
        x
    })
}
#[unsafe(no_mangle)]
pub fn slice(x: &[u8], y: &mut u64, k: u64) -> u64 {
    once(move || {
        *y = x.len() as u64 + k;
        *y
    })
}

#![no_std]
#[inline(never)]
fn wrap(f: impl FnMut() -> u64) -> impl FnMut() -> u64 {
    let mut f = f;
    move || f() + 3
}
#[inline(never)]
fn nest(f: &mut &mut impl FnMut() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn apply(mut f: impl FnMut() -> u64) -> u64 {
    nest(&mut &mut f)
}
#[unsafe(no_mangle)]
pub fn direct(x: &mut u64) -> u64 {
    apply(wrap(move || {
        *x += 2;
        *x
    }))
}
#[inline(never)]
fn both<'a>(x: &'a mut u64, y: &'a u64) -> impl FnMut() -> u64 + 'a {
    move || {
        *x += *y;
        *x
    }
}
#[unsafe(no_mangle)]
pub fn pair(x: &mut u64, y: &u64) -> u64 {
    apply(both(x, y))
}
#[inline(never)]
fn make<'a>(x: &'a mut u64, y: &'a u64, k: u64) -> impl FnMut() -> u64 + 'a {
    move || {
        *x += *y + k;
        *x
    }
}
#[unsafe(no_mangle)]
pub fn indirect(x: &mut u64, y: &u64) -> u64 {
    apply(make(x, y, 11))
}

#[inline(never)]
fn mixed(x: &mut u64, k: u64) -> impl FnMut() -> u64 + '_ {
    move || {
        *x += k;
        *x
    }
}
#[unsafe(no_mangle)]
pub fn mix(x: &mut u64) -> u64 {
    apply(mixed(x, 7))
}
#[inline(never)]
fn triple(f: &mut &mut &mut impl FnMut() -> u64) -> u64 {
    f()
}
#[unsafe(no_mangle)]
pub fn deep(x: &mut u64) -> u64 {
    triple(&mut &mut &mut move || {
        *x += 13;
        *x
    })
}

#[inline(never)]
fn slice(x: &[u8]) -> impl Fn() -> u64 + '_ {
    move || x.len() as u64
}
#[unsafe(no_mangle)]
pub fn view(x: &[u8]) -> u64 {
    slice(x)()
}

#[unsafe(no_mangle)]
pub fn shared(x: &u64) -> u64 {
    apply(wrap(move || *x))
}

#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub fn status(ok: bool) -> core::fmt::Result {
    if ok { Ok(()) } else { Err(core::fmt::Error) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn decode(x: core::fmt::Result) -> u64 {
    match x {
        Ok(()) => 37,
        Err(_) => 81,
    }
}
#[unsafe(no_mangle)]
pub fn relay(x: u64) -> u64 {
    decode(status(x != 0))
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn choice(x: Option<core::cmp::Ordering>) -> Option<core::cmp::Ordering> {
    x
}
#[unsafe(no_mangle)]
pub fn check(x: u64) -> u64 {
    match choice(if x == 0 {
        None
    } else {
        Some(core::cmp::Ordering::Less)
    }) {
        None => 17,
        Some(core::cmp::Ordering::Less) => 91,
        _ => 88,
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn empty() -> core::marker::PhantomData<u32> {
    core::marker::PhantomData
}
#[unsafe(no_mangle)]
pub fn zst(x: u64) -> u64 {
    let _ = empty();
    x
}

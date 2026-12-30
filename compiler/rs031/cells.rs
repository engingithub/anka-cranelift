#![no_std]

pub struct Empty;
#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect(_: &&Empty) -> usize {
    37
}

#[unsafe(no_mangle)]
pub fn relay(x: &Empty) -> usize {
    inspect(&x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect_text(x: &&&str) -> usize {
    x.len()
}

#[unsafe(no_mangle)]
pub fn relay_text(x: &&str) -> usize {
    inspect_text(&x)
}

#[cfg(wrong_type)]
pub struct Other;
#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn mismatch(x: &Other) -> usize {
    inspect(unsafe { core::mem::transmute::<&&Other, &&Empty>(&x) })
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn count_slice(x: &mut &mut [u8]) -> usize {
    x.len()
}

#[unsafe(no_mangle)]
pub fn relay_slice(mut x: &mut [u8]) -> usize {
    count_slice(&mut x)
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn count_slot(x: &mut &mut &[u8]) -> usize {
    x.len()
}

#[unsafe(no_mangle)]
pub fn relay_slot(mut x: &mut &[u8]) -> usize {
    let first = x.len();
    first + count_slot(&mut x)
}

#[cfg(exposed)]
#[unsafe(no_mangle)]
pub fn stale(mut x: &mut &[u8]) -> usize {
    let _ = count_slot(&mut x);
    x.len()
}

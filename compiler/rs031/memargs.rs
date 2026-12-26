#![no_std]
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn put(a: i32, b: i32, p: &mut i32) -> i32 {
    *p = b;
    a
}
#[unsafe(no_mangle)]
pub fn required(a: i32, b: i32) -> u64 {
    let mut x = 0;
    let y = put(a, b, &mut x);
    (x as u32 as u64) << 32 | y as u32 as u64
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn maybe(a: u32, b: u32, p: Option<&mut u32>) -> u32 {
    if let Some(x) = p {
        *x = b;
        a
    } else {
        b
    }
}
#[unsafe(no_mangle)]
pub fn present(a: u32, b: u32) -> u64 {
    let mut x = 0;
    let y = maybe(a, b, Some(&mut x));
    (x as u64) << 32 | y as u64
}
#[unsafe(no_mangle)]
pub fn absent(a: u32, b: u32) -> u32 {
    maybe(a, b, None)
}
#[unsafe(no_mangle)]
pub unsafe fn prefix(mut dst: u64, src: u64, n: usize) -> u64 {
    unsafe {
        core::ptr::copy_nonoverlapping(
            (&raw const src).cast::<u8>(),
            (&raw mut dst).cast::<u8>(),
            n,
        )
    }
    dst
}
#[unsafe(no_mangle)]
pub unsafe fn raw(dst: *mut u8, src: *const u8, n: usize) {
    unsafe { core::ptr::copy_nonoverlapping(src, dst, n) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn packet(
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    g: u32,
    h: u32,
    p: Option<&mut u32>,
) -> u32 {
    if let Some(x) = p {
        *x = h;
    }
    a ^ b ^ c ^ d ^ e ^ f ^ g
}
#[unsafe(no_mangle)]
pub fn stacked(a: u32, b: u32) -> u64 {
    let mut x = 0;
    let y = packet(a, 3, 3, 4, 5, 6, 7, b, Some(&mut x));
    (x as u64) << 32 | y as u64
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn split(
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    e: u32,
    f: u32,
    p: Option<&mut u32>,
) -> u32 {
    if let Some(x) = p {
        *x = f;
    }
    a ^ b ^ c ^ d ^ e
}
#[unsafe(no_mangle)]
pub fn straddle(a: u32, b: u32) -> u64 {
    let mut x = 0;
    let y = split(a, 2, 3, 4, 5, b, Some(&mut x));
    (x as u64) << 32 | y as u64
}
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn replaceword(p: &mut i64, v: i64) -> i64 {
    let old = *p;
    *p = v;
    old
}
#[unsafe(no_mangle)]
pub fn viaword(mut a: i64, b: i64) -> i64 {
    let old = replaceword(&mut a, b);
    old ^ a
}

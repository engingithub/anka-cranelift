#![no_std]
#[repr(align(16))]
pub struct Empty;
#[inline(never)]
#[unsafe(no_mangle)]
pub fn see(_: &Empty, x: u64) -> u64 {
    x + 1
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn keep(x: &mut Empty) -> &mut Empty {
    x
}
#[unsafe(no_mangle)]
pub fn check(x: u64) -> u64 {
    let mut e = Empty;
    see(keep(&mut e), x)
}
#[unsafe(no_mangle)]
pub fn promoted(x: u64) -> u64 {
    see(&Empty, x)
}
#[unsafe(no_mangle)]
pub fn constant() -> &'static Empty {
    &Empty
}
#[unsafe(no_mangle)]
pub fn after(x: u64) -> u64 {
    see(constant(), x)
}
#[unsafe(no_mangle)]
pub fn unit(_: &(), _: &[u64; 0], x: u64) -> u64 {
    x
}
#[unsafe(no_mangle)]
pub fn several(x: u64) -> u64 {
    unit(&(), &[], x)
}
// Staging the zero-sized token must not consume any ordinary literal slot.
#[inline(never)]
#[unsafe(no_mangle)]
pub fn mixed(_: &Empty, y: &u64, x: u64) -> u64 {
    *y + x
}
#[unsafe(no_mangle)]
pub fn combined(x: u64) -> u64 {
    mixed(&Empty, &11, x)
}
#[unsafe(no_mangle)]
pub fn identity(x: &[f64; 0]) -> &[f64; 0] {
    x
}

// Both calls reload the alignment constant from a stack field. The
// closure also captures a real reference in the neighboring word.
#[unsafe(no_mangle)]
pub fn shared_spill(e: Empty, x: u64) -> u64 {
    let args = (&e,);
    see(args.0, x)
}

#[inline(never)]
fn apply(mut f: impl FnMut() -> u64) -> u64 {
    f()
}

#[inline(never)]
fn capture(mut e: (), x: &u64) -> u64 {
    apply(|| {
        let _ = &mut e;
        *x
    })
}

#[unsafe(no_mangle)]
pub fn closure_spill(x: u64) -> u64 {
    capture((), &x)
}

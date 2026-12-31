#![no_std]

#[inline(never)]
#[unsafe(no_mangle)]
pub fn receive(
    p: *mut u8,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
    dropper: Option<unsafe fn(*mut u8)>,
) {
    let _ = (p, a, b, c, d, e, f, dropper);
}

#[unsafe(no_mangle)]
pub unsafe fn send_byte(p: *mut u8) {
    receive(p, 1, 2, 3, 4, 5, 6, Some(|ptr| unsafe { *ptr = 42 }));
}

#[repr(C)]
pub struct Saved {
    key: &'static usize,
    value: *const (),
}

#[inline(never)]
fn invoke(f: impl FnOnce() -> *const ()) -> *const () {
    f()
}

#[unsafe(no_mangle)]
pub fn restore(saved: &mut Saved) -> *const () {
    invoke(|| saved.value)
}

#[unsafe(no_mangle)]
pub unsafe fn send_none(p: *mut u8) {
    receive(p, 1, 2, 3, 4, 5, 6, None);
}

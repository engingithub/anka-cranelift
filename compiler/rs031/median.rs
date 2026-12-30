#![no_std]
#[inline(never)]
unsafe fn pick<T>(
    mut a: *const T,
    mut b: *const T,
    mut c: *const T,
    n: usize,
    choice: &mut usize,
) -> *const T {
    if n != 0 {
        // Retain all three results across calls before updating the candidates.
        let left = unsafe { pick(a, b, c, n - 1, choice) };
        let middle = unsafe { pick(b, c, a, n - 1, choice) };
        let right = unsafe { pick(c, a, b, n - 1, choice) };
        a = left;
        b = middle;
        c = right;
    }
    // As in median3_rec, the caller supplies three valid shared pointees.
    unsafe { choose(&*a, &*b, &*c, *choice) }
}
#[inline(never)]
fn choose<T>(a: &T, b: &T, c: &T, choice: usize) -> *const T {
    if choice == 0 {
        a
    } else if choice == 1 {
        b
    } else {
        c
    }
}
#[unsafe(no_mangle)]
pub unsafe fn select(
    a: *const usize,
    b: *const usize,
    c: *const usize,
    n: usize,
    mut choice: usize,
) -> *const usize {
    unsafe { pick(a, b, c, n, &mut choice) }
}
#[repr(C)]
pub struct Item(pub usize, pub *const u8);
#[unsafe(no_mangle)]
pub unsafe fn erased(
    a: *const Item,
    b: *const Item,
    c: *const Item,
    n: usize,
    mut choice: usize,
) -> *const Item {
    unsafe { pick(a, b, c, n, &mut choice) }
}

#[cfg(mismatch)]
#[unsafe(no_mangle)]
pub fn mismatch(a: *const usize, n: usize) -> *const i64 {
    if n == 0 {
        a as *const i64
    } else {
        mismatch(a, n - 1)
    }
}

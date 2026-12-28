#![no_std]
#![allow(internal_features)]
#![feature(core_intrinsics)]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn observe(_: u64) {}
struct Guard(u64);
impl Drop for Guard {
    #[inline(never)]
    fn drop(&mut self) {
        observe(self.0);
    }
}
struct Pair(u64, u64);
impl Drop for Pair {
    #[inline(never)]
    fn drop(&mut self) {
        observe(self.0 + self.1);
    }
}
#[repr(align(16))]
struct Empty;
impl Drop for Empty {
    #[inline(never)]
    fn drop(&mut self) {
        observe(99);
    }
}
#[unsafe(no_mangle)]
pub fn run(x: u64) -> u64 {
    let _g = Guard(x);
    let _e = Empty;
    let _pair = Pair(x, 3);
    x + 1
}
#[unsafe(no_mangle)]
pub fn early(x: u64) -> u64 {
    let _g = Guard(x);
    if x == 0 {
        return 42;
    }
    let _e = Empty;
    x
}

// The outer glue drops a projected field after monomorphization.
#[repr(C)]
struct Outer(u64, Guard);
#[inline(never)]
fn release<T>(_x: T) {}
#[unsafe(no_mangle)]
pub fn nested(x: u64) -> u64 {
    release(Outer(1, Guard(x)));
    x
}

struct PointerGuard<T>(*mut T);
impl<T> Drop for PointerGuard<T> {
    fn drop(&mut self) {
        observe(self.0.is_null() as u64);
    }
}

// Both locals stay live across forget. The caller checks which one
// changed and verifies that the guard did not call observe.
#[unsafe(no_mangle)]
pub fn choose_word(x: usize) -> usize {
    let mut left = 17usize;
    let mut right = 23usize;
    let ptr = core::intrinsics::select_unpredictable(x != 0, &raw mut left, &raw mut right);
    unsafe {
        *ptr = 42;
    }
    core::mem::forget(PointerGuard(ptr));
    left * 256 + right
}

#[repr(C)]
pub struct TaggedGuard(pub u64, pub *const u8);
impl Drop for TaggedGuard {
    #[inline(never)]
    fn drop(&mut self) {
        observe(self.0);
    }
}
#[unsafe(no_mangle)]
pub unsafe fn release_slice(x: *mut [TaggedGuard]) {
    unsafe { core::ptr::drop_in_place(x) }
}
#[unsafe(no_mangle)]
pub unsafe fn release_array(x: &mut [TaggedGuard; 2]) {
    unsafe { core::ptr::drop_in_place(x) }
}

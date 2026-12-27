#![no_std]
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

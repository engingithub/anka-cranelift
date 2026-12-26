#![no_std]
#[unsafe(export_name = "memcmp")]
#[inline(never)]
pub unsafe extern "C" fn compare(s1: *const u8, s2: *const u8, n: usize) -> i32 {
    let mut i = 0;
    while i < n {
        let a = unsafe { *s1.wrapping_add(i) };
        let b = unsafe { *s2.wrapping_add(i) };
        if a != b {
            return i32::from(a) - i32::from(b);
        }
        i += 1;
    }
    0
}
#[unsafe(no_mangle)]
pub fn check(x: u8, y: u8, n: usize) -> i32 {
    let a = [1, x, 3];
    let b = [1, y, 3];
    unsafe { compare(a.as_ptr(), b.as_ptr(), n) }
}

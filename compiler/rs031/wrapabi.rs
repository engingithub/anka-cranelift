#![no_std]
use core::{iter::Rev, slice::IterMut};
#[unsafe(no_mangle)]
#[inline(never)]
pub fn bump(i: &mut Rev<IterMut<'_, u32>>) -> u32 {
    match i.next() {
        Some(v) => {
            *v = v.wrapping_add(1);
            *v
        }
        None => 0,
    }
}
#[unsafe(no_mangle)]
pub fn drain(s: &mut [u32]) -> u32 {
    let mut it = s.iter_mut().rev();
    bump(&mut it).wrapping_mul(100).wrapping_add(bump(&mut it))
}
#[unsafe(export_name = "memcpy")]
#[inline(never)]
pub unsafe extern "C" fn forward(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    unsafe { copy_bytes(d, s, n) }
}
// Mirror the out-of-line forwarding wrapper in compiler_builtins.
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe extern "C" fn copy_bytes(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    let mut i = 0;
    while i < n {
        unsafe { *d.wrapping_add(i) = *s.wrapping_add(i) };
        i += 1
    }
    d
}
#[unsafe(export_name = "memmove")]
#[inline(never)]
pub unsafe extern "C" fn moving(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    // ABI fixture for ranges up to four bytes. Snapshot before writing.
    let mut tmp = [0u8; 4];
    unsafe {
        forward(tmp.as_mut_ptr(), s, n);
        forward(d, tmp.as_ptr(), n);
    }
    d
}
#[unsafe(no_mangle)]
// Safety: n <= 4.
pub unsafe fn copied(x: u8, n: usize) -> u32 {
    let mut d = [9u8, 8, 7, 6];
    let s = [x, 2, 3, 4];
    let p = unsafe { forward(d.as_mut_ptr(), s.as_ptr(), n) };
    if n != 0 {
        unsafe { *p = (*p).wrapping_add(1) }
    }
    u32::from_le_bytes(d)
}
#[unsafe(no_mangle)]
// Safety: n <= 3.
pub unsafe fn shifted(x: u8, n: usize) -> u32 {
    let mut d = [x, 2u8, 3, 4];
    let p = d.as_mut_ptr();
    unsafe {
        moving(p.wrapping_add(1), p, n);
    }
    u32::from_le_bytes(d)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe extern "C" fn memset(d: *mut u8, c: i32, n: usize) -> *mut u8 {
    unsafe { fill_bytes(d, c, n) }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe extern "C" fn fill_bytes(d: *mut u8, c: i32, n: usize) -> *mut u8 {
    let mut i = 0;
    while i < n {
        unsafe { *d.wrapping_add(i) = c as u8 };
        i += 1;
    }
    d
}
#[unsafe(no_mangle)]
// Safety: n <= 3.
pub unsafe fn filled(x: i32, n: usize) -> u32 {
    let mut d = [x as u8, 8, 7, 6];
    let p = unsafe { memset(d.as_mut_ptr().wrapping_add(1), x, n) };
    if n != 0 {
        unsafe { *p = (*p).wrapping_add(1) }
    }
    u32::from_le_bytes(d)
}

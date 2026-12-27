#![no_std]
use core::ptr::NonNull;

#[unsafe(no_mangle)]
pub unsafe fn nn_add(x: &[u32], n: usize) -> u32 {
    let p = NonNull::from_ref(x).cast::<u32>();
    unsafe { *p.add(n).as_ref() }
}
#[unsafe(no_mangle)]
pub unsafe fn nn_back(x: &[u32], n: usize) -> u32 {
    let p = NonNull::from_ref(x).cast::<u32>();
    unsafe { *p.add(x.len()).sub(n).as_ref() }
}
#[unsafe(no_mangle)]
pub unsafe fn nn_offset(x: &mut [u32], n: isize) -> u32 {
    let p = NonNull::from_mut(x).cast::<u32>();
    unsafe {
        let mut q = p.add(1).offset(n);
        *q.as_mut() = 77;
        *q.as_ref()
    }
}
#[unsafe(no_mangle)]
pub fn nn_next(x: &[u32]) -> u32 {
    match x.iter().next() {
        Some(n) => *n,
        None => 99,
    }
}
#[unsafe(no_mangle)]
pub fn nn_last(x: &[u32]) -> u32 {
    match x.iter().next_back() {
        Some(n) => *n,
        None => 99,
    }
}
#[unsafe(no_mangle)]
pub unsafe fn nn_equal(x: &[u32], n: usize) -> bool {
    let p = NonNull::from_ref(x).cast::<u32>();
    unsafe { p.add(n) == p.add(x.len()) }
}

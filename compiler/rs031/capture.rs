#![no_std]
#[inline(never)]
fn invoke<F: FnOnce(usize) -> u64>(f: F, i: usize) -> u64 {
    f(i)
}
#[unsafe(no_mangle)]
pub fn take(s: &[u64], i: usize) -> u64 {
    invoke(move |i| s[i], i)
}
#[unsafe(no_mangle)]
pub fn cap(i: usize) -> u64 {
    take(&[19, 23, 29], i)
}
#[unsafe(no_mangle)]
pub fn change(s: &mut [u16], i: usize) -> u64 {
    invoke(
        move |i| {
            s[i] = 27;
            s.len() as u64
        },
        i,
    )
}
#[repr(C)]
pub struct Record<T: ?Sized> {
    start: usize,
    end: usize,
    data: T,
}
#[unsafe(no_mangle)]
pub fn head(s: &mut Record<[u64]>, i: usize) -> u64 {
    let s = &*s;
    invoke(move |i| s.data[i] + s.start as u64, i)
}
#[unsafe(no_mangle)]
pub fn fixed(i: usize) -> u64 {
    let mut h = Record {
        start: 7,
        end: 2,
        data: [11, 13],
    };
    head(&mut h, i)
}
#[unsafe(no_mangle)]
pub fn update(i: usize) -> u64 {
    let mut s = [1u16, 2, 3];
    let len = change(&mut s, i);
    s[1] as u64 + len
}
#[unsafe(no_mangle)]
pub fn pair(s: &[(f64, f64)], i: Option<usize>) -> Option<(f64, f64)> {
    i.map(move |i| s[i])
}

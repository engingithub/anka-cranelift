#![no_std]
#[unsafe(no_mangle)]
pub fn pad(p: *const u8) -> usize {
    (p as usize).wrapping_neg() & 7
}
#[unsafe(no_mangle)]
pub fn residue(p: *const u8, i: usize) -> usize {
    p.wrapping_add(i) as usize & 15
}
#[unsafe(no_mangle)]
pub fn before(p: *const u8, i: usize, j: usize) -> bool {
    p.wrapping_add(i) < p.wrapping_add(j)
}
#[unsafe(no_mangle)]
pub fn looped(p: *const u8, n: usize) -> usize {
    let end = p.wrapping_add(n);
    let mut q = p;
    let mut i: usize = 0;
    while q < end {
        q = q.wrapping_add(1);
        i = i.wrapping_add(1);
    }
    i
}
#[unsafe(no_mangle)]
pub fn empty() -> &'static str {
    ""
}
#[unsafe(no_mangle)]
pub fn offset8(p: *const u64, n: usize) -> bool {
    p < p.wrapping_add(n)
}
#[unsafe(no_mangle)]
pub fn empty_bytes() -> &'static [u8] {
    b""
}

// The caller supplies the one-past pointer of a nonempty byte region.
#[unsafe(no_mangle)]
pub unsafe fn previous(end: *const u8) -> u8 {
    unsafe { *end.wrapping_sub(1) }
}

#![no_std]

#[inline(never)]
fn descend(a: &u64, x: u64, b: &u64, y: u64, n: u32, pivot: &u64, out: &mut u64) {
    if n == 0 {
        *out = *pivot;
        return;
    }
    descend(b, y, a, x, n - 1, a, out);
    *out = *out * 10 + *pivot + x;
}

#[unsafe(no_mangle)]
pub fn folded(n: u32) -> u64 {
    let mut out = 0;
    descend(&1, 2, &3, 4, n, &5, &mut out);
    out
}

#[cfg(nonunit)]
#[unsafe(no_mangle)]
pub fn unsupported(n: u64) -> u64 {
    if n == 0 { 0 } else { unsupported(n - 1) + n }
}

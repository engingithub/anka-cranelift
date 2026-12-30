#![no_std]

#[inline(never)]
fn tail(s: &[u8]) -> &[u8] {
    match s.split_first() {
        Some((_, rest)) => rest,
        None => s,
    }
}

#[unsafe(no_mangle)]
pub fn joined(s: &[u8], skip: usize) -> usize {
    let (chosen, count) = if skip == 0 {
        (s, 1usize)
    } else {
        (tail(s), 2usize)
    };
    let first = match chosen.split_first() {
        Some((v, _)) => *v,
        None => 0,
    };
    count * 65536 + chosen.len() * 256 + first as usize
}

#[unsafe(no_mangle)]
pub fn leading(s: &[u8], skip: usize) -> usize {
    let (count, chosen) = if skip == 0 {
        (1usize, s)
    } else {
        (2usize, tail(s))
    };
    let first = match chosen.split_first() {
        Some((v, _)) => *v,
        None => 0,
    };
    count * 65536 + chosen.len() * 256 + first as usize
}

#[unsafe(no_mangle)]
pub fn fused(x: &[u8]) -> usize {
    let mut it = x.iter().map(|c| *c as usize).fuse();
    let a = match it.next() {
        Some(v) => v,
        None => 0,
    };
    let b = match it.next() {
        Some(v) => v,
        None => 0,
    };
    a * 256 + b
}

#[inline(never)]
fn indexed(n: usize) -> Option<(usize, char)> {
    if n == 0 { None } else { Some((n, 'é')) }
}

#[unsafe(no_mangle)]
pub fn exhausted(s: &[u8]) -> usize {
    match indexed(s.len()) {
        Some((i, ch)) => i * 256 + ch as usize,
        None => 7,
    }
}

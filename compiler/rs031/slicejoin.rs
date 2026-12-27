#![no_std]

#[inline(never)]
fn digits(mut s: &[u8]) -> &[u8] {
    while let Some((b, tail)) = s.split_first() {
        if *b < b'0' || *b > b'9' {
            break;
        }
        s = tail;
    }
    s
}

#[unsafe(no_mangle)]
pub fn scan(s: &[u8]) -> usize {
    let rest = digits(s);
    match rest.split_first() {
        Some((b, _)) => rest.len() * 256 + *b as usize,
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn swap<'a>(mut a: &'a [u8], mut b: &'a [u8], mut n: usize) -> usize {
    while n != 0 {
        let t = a;
        a = b;
        b = t;
        n -= 1;
    }
    let x = match a.split_first() {
        Some((v, _)) => *v,
        None => 0,
    };
    let y = match b.split_first() {
        Some((v, _)) => *v,
        None => 0,
    };
    a.len() * 0x1000000 + b.len() * 0x10000 + (x as usize) * 256 + y as usize
}

#[unsafe(no_mangle)]
pub fn which(s: &[u8]) -> usize {
    let chosen: &[u8] = match s.len() {
        0 => b"42!",
        1 => b"7?",
        _ => s,
    };
    scan(chosen)
}

#[inline(never)]
fn bump(s: &mut [u8]) -> usize {
    if let [first, ..] = s {
        *first += 1;
        *first as usize
    } else {
        0
    }
}
#[unsafe(no_mangle)]
pub fn stacked<'a>(a: &'a mut [u8], b: &'a mut [u8], flag: usize) -> usize {
    let s = if flag == 0 { a } else { b };
    bump(s) + s.len() * 256
}

#[inline(never)]
fn maybe_bytes(bytes: &mut [u8]) -> Option<&mut [u8]> {
    if bytes.len() == 2 { None } else { Some(bytes) }
}

#[inline(never)]
fn forward_bytes(bytes: Option<&mut [u8]>) -> Option<&mut [u8]> {
    bytes
}

#[unsafe(no_mangle)]
pub fn edit_bytes(bytes: &mut [u8]) -> usize {
    match forward_bytes(maybe_bytes(bytes)) {
        Some(s) => s.len() * 256 + bump(s),
        None => 255,
    }
}

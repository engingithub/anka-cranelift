#![no_std]

#[inline(never)]
fn choose(bytes: &[u8], present: bool) -> Option<&[u8]> {
    if present { Some(bytes) } else { None }
}

#[unsafe(no_mangle)]
pub fn reverse_dot(bytes: &[u8], present: bool) -> u64 {
    let head = choose(bytes, present);
    if head == Some(b"") {
        1
    } else {
        if head.map(|s| s).is_none() { 0 } else { 2 }
    }
}

#[cfg(other)]
#[inline(never)]
fn unrelated(a: &Option<&[u8]>, b: &Option<&[u8]>) -> bool {
    a == b
}

#[cfg(other)]
#[unsafe(no_mangle)]
pub fn compare_other(a: &Option<&[u8]>) -> bool {
    unrelated(a, &Some(b""))
}

#[unsafe(no_mangle)]
pub fn reverse_pair(bytes: &[u8]) -> (Option<&[u8]>, Option<&[u8]>) {
    let head = choose(bytes, bytes.len() == 2);
    (head.map(|s| s), Some(bytes))
}

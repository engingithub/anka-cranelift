#![no_std]

#[unsafe(no_mangle)]
pub fn remainder(s: &str) -> usize {
    let mut chars = s.chars();
    let _ = chars.next();
    let tail = chars.as_str();
    if tail.is_empty() {
        0
    } else {
        tail.len() * 256 + unsafe { *tail.as_ptr() } as usize
    }
}

#[unsafe(no_mangle)]
pub fn duplicate<'a>(s: &core::str::EscapeDebug<'a>) -> core::str::EscapeDebug<'a> {
    s.clone()
}

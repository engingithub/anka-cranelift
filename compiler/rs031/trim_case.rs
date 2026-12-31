#![no_std]

#[inline(never)]
fn space(c: char) -> bool {
    c == ' '
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn trim(s: &str) -> &str {
    #[cfg(not(closure_predicate))]
    let result = s.trim_matches(space);
    // Same size, different predicate representation. No FnDef evidence.
    #[cfg(closure_predicate)]
    let result = s.trim_matches(|c| space(c));
    result
}

#[unsafe(no_mangle)]
pub fn exercise(which: u8) -> usize {
    let s = match which {
        0 => "",
        1 => "   ",
        2 => " a b  ",
        3 => " x",
        4 => "y  ",
        5 => "é",
        _ => " é🦀 ",
    };
    let bytes = trim(s).as_bytes();
    if bytes.is_empty() {
        0
    } else {
        (bytes.len() << 16) | ((bytes[0] as usize) << 8) | bytes[bytes.len() - 1] as usize
    }
}

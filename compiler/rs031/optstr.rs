#![no_std]

#[unsafe(no_mangle)]
pub fn opt_len(s: Option<&str>, fallback: usize) -> usize {
    s.map_or(fallback, |text| text.len())
}

#[unsafe(no_mangle)]
pub fn opt_record(text: Option<&str>, fallback: usize) -> usize {
    let row = text.map_or_else(|| [fallback, 0, 0], |s| [s.len(), 1, 2]);
    row[0]
}

#[unsafe(no_mangle)]
pub fn opt_char(s: Option<&str>, fallback: usize) -> usize {
    let ch = s.and_then(|text| {
        if text.len() == 0 {
            None
        } else {
            Some(text.as_bytes()[0] as char)
        }
    });
    match ch {
        Some(c) => c as usize,
        None => fallback,
    }
}

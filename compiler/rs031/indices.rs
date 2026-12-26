#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn make(s: &str) -> core::str::CharIndices<'_> {
    s.char_indices()
}
#[unsafe(no_mangle)]
pub fn inspect(x: u8) -> usize {
    let b = [x & 127, 0xc3, 0xa9];
    // Both the empty prefix and the entire array are valid UTF-8.
    let s = unsafe {
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(
            b.as_ptr(),
            3 * usize::from(x != 0),
        ))
    };
    let it = make(s);
    let n = it.offset();
    let rest = it.as_str();
    if rest.is_empty() {
        return n;
    }
    n * 65536 + rest.len() * 256 + usize::from(unsafe { *rest.as_ptr() })
}

// Force the opposite field order and a nonzero logical offset.
#[repr(C)]
pub struct Shifted<'a> {
    prefix: usize,
    iter: core::str::Chars<'a>,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn shifted(s: &str, n: usize) -> Shifted<'_> {
    Shifted {
        prefix: n,
        iter: unsafe {
            core::str::from_utf8_unchecked(core::slice::from_raw_parts(
                s.as_ptr().add(n),
                s.len() - n,
            ))
        }
        .chars(),
    }
}
#[unsafe(no_mangle)]
pub fn offset(x: u8) -> usize {
    let b = [x & 127, 0xc3, 0xa9];
    // Skip the first ASCII byte. The suffix encodes one two-byte character.
    let s = unsafe { core::str::from_utf8_unchecked(&b) };
    let r = unsafe { shifted(s, 1) };
    let rest = r.iter.as_str();
    if rest.is_empty() {
        return 0;
    }
    r.prefix * 65536 + rest.len() * 256 + usize::from(unsafe { *rest.as_ptr() })
}

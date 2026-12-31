#![no_std]

#[unsafe(no_mangle)]
pub fn dot_array(bytes: &[u8]) -> bool {
    bytes == b".."
}

#[cfg(other)]
#[inline(never)]
fn unrelated(bytes: &&[u8], pattern: &&[u8; 2]) -> bool {
    *bytes == *pattern
}

#[cfg(other)]
#[unsafe(no_mangle)]
pub fn dot_other(bytes: &[u8]) -> bool {
    unrelated(&bytes, &b"..")
}

#[unsafe(no_mangle)]
pub fn dot_pair(bytes: &[u8]) -> (&[u8], Option<&[u8]>) {
    if bytes == b".." {
        (bytes, None)
    } else {
        (bytes, Some(bytes))
    }
}

#![no_std]
#[unsafe(no_mangle)]
pub fn first(x: &[u8]) -> Option<usize> {
    x.utf8_chunks().map(|c| c.valid().len()).next()
}

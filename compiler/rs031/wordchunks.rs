#![no_std]

#[unsafe(no_mangle)]
#[inline(never)]
pub fn walk(words: &[usize], size: usize) -> usize {
    // Encode each chunk as its length and first word.
    let mut sum = 0;
    for chunk in words.chunks(size) {
        sum = sum * 100 + chunk.len() * 10 + unsafe { *chunk.get_unchecked(0) };
    }
    sum
}

#[unsafe(no_mangle)]
pub fn exercise(size: usize) -> usize {
    if size == 0 {
        return walk(&[], 192);
    }
    walk(&[1, 2, 3, 4, 5], size)
}

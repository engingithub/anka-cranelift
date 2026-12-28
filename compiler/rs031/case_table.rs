#![no_std]
static KEYS: &[(char, u32); 1554] = &KEY_DATA;
static MULTI: &[[char; 3]; 102] = &MULTI_DATA;

// Keep the last key beyond the first page and its mapping at the
// end of the second table. Rust stores the references in separate cells.
const KEY_DATA: [(char, u32); 1554] = {
    let mut rows = [('a', 0); 1554];
    rows[512] = ('b', 1);
    rows[1553] = ('c', 101);
    rows
};

const MULTI_DATA: [[char; 3]; 102] = {
    let mut rows = [['S', 'S', '\0']; 102];
    rows[1] = ['i', '\u{307}', '\0'];
    rows[101] = ['F', 'F', 'I'];
    rows
};

#[inline(never)]
fn key(rows: &[(char, u32)], index: usize) -> u32 {
    rows[index].1
}

#[inline(never)]
fn expand(rows: &[[char; 3]], index: usize) -> [char; 3] {
    rows[index]
}

#[unsafe(no_mangle)]
pub fn case_mapping(index: usize) -> [char; 3] {
    expand(MULTI, key(KEYS, index) as usize)
}

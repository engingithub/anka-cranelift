#![no_std]

const FIRST: &[(u8, u8)] = &[(1, 9), (3, 7), (5, 2)];
const SECOND: &[(u8, u8)] = &[(7, 3), (8, 6)];

#[inline(never)]
#[unsafe(no_mangle)]
pub fn lookup(table: &[(u8, u8)], i: usize) -> usize {
    if i >= table.len() {
        return table.len();
    }
    let &(a, b) = unsafe { table.get_unchecked(i) };
    table.len() * 100 + a as usize * 10 + b as usize
}

#[unsafe(no_mangle)]
pub fn exercise(i: usize) -> usize {
    lookup(FIRST, i) * 1000 + lookup(SECOND, i)
}

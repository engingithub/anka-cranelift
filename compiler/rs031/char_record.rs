#![no_std]

#[repr(C)]
pub struct Cursor<'a> {
    iter: core::str::Chars<'a>,
    start: usize,
    count: u32,
    active: bool,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn remaining(cursor: &Cursor<'_>) -> usize {
    cursor.iter.as_str().len()
}

#[unsafe(no_mangle)]
pub fn inspect(cursor: &mut Cursor<'_>) -> usize {
    remaining(cursor)
}

#[repr(transparent)]
pub struct Adapter<'a>(Cursor<'a>);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn owned(mut adapter: Adapter<'_>) -> usize {
    inspect(&mut adapter.0)
}

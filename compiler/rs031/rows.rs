#![no_std]
extern crate alloc;
use alloc::boxed::Box;

#[repr(C)]
pub struct Row(pub u64, pub u64, pub u64);

#[repr(C)]
pub struct Entry {
    pub rows: Box<[Row]>,
    pub first: u64,
    pub last: u64,
}

#[repr(C)]
pub struct Entries {
    pub items: Box<[Entry]>,
}

#[unsafe(no_mangle)]
/// # Safety
/// Both indices must be in range. The linked test also checks that
/// the target traps invalid indices before reading a row.
pub unsafe fn read_row(entries: &Entries, i: usize, j: usize) -> u64 {
    unsafe { entries.items.get_unchecked(i).rows.get_unchecked(j).0 }
}

unsafe extern "Rust" {
    fn choose_entry(e: &Entry, i: usize) -> Option<&Entry>;
}

#[unsafe(no_mangle)]
pub fn row_count(e: &Entry, i: usize) -> usize {
    match unsafe { choose_entry(e, i) } {
        Some(item) => item.rows.len(),
        None => 0,
    }
}

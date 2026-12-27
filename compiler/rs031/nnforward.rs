#![no_std]
#[unsafe(no_mangle)]
pub fn first(x: &mut core::slice::Iter<'_, u8>) -> Option<usize> {
    x.position(|b| *b == 7)
}
#[unsafe(no_mangle)]
pub fn last(x: &mut core::slice::Iter<'_, u32>) -> Option<usize> {
    x.rposition(|b| *b == 7)
}

#[unsafe(no_mangle)]
pub fn same(x: core::ptr::NonNull<u32>) -> usize {
    // Both arguments are copies of one protected cursor.
    unsafe { x.offset_from_unsigned(x) }
}

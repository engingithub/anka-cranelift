#![no_std]

#[repr(C)]
pub struct Node<'a>(&'a u8, usize);
#[repr(C)]
pub struct Handle<'a>(Node<'a>, usize);

type Position<'a> = Result<Handle<'a>, Node<'a>>;

#[inline(never)]
#[unsafe(no_mangle)]
pub fn take_handle(value: Position<'_>) -> Option<Handle<'_>> {
    match value {
        Ok(handle) => Some(handle),
        Err(_) => None,
    }
}

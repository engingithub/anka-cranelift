#![no_std]

#[derive(Clone)]
#[repr(C, u8)]
pub enum Prefix<'a> {
    Bytes(&'a [u8]),
    Empty,
}

#[derive(Clone)]
#[repr(C)]
pub struct Cursor<'a> {
    path: &'a [u8],
    other: &'a [u8],
    prefix: Prefix<'a>,
    trim: bool,
}

#[inline(never)]
fn path_join_trim(c: &mut Cursor<'_>) {
    c.path = c.other;
}

#[inline(never)]
fn path_join_view(bytes: &[u8]) -> &[u8] {
    bytes
}

#[unsafe(no_mangle)]
pub fn path_join<'a>(c: &Cursor<'a>) -> &'a [u8] {
    let mut local = c.clone();
    if local.trim {
        path_join_trim(&mut local);
    }
    #[cfg(not(crossed))]
    let view = local.path;
    #[cfg(crossed)]
    let view = unsafe {
        let (ptr, _) = core::mem::transmute::<&[u8], (*const u8, usize)>(local.path);
        core::mem::transmute::<(*const u8, usize), &[u8]>((ptr, local.other.len()))
    };
    path_join_view(view)
}

#![no_std]
#[repr(C)]
pub struct Record<T: ?Sized> {
    pub start: usize,
    pub end: usize,
    pub data: T,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn unsize(x: &mut Record<[(f64, f64); 7]>) -> &mut Record<[(f64, f64)]> {
    x
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn edit(x: &mut Record<[(f64, f64)]>) -> usize {
    x.start = 8;
    x.data[6].1 = 2.;
    x.data.len()
}
#[unsafe(no_mangle)]
pub fn send(x: &mut Record<[(f64, f64); 7]>) -> usize {
    edit(unsize(x))
}
#[unsafe(no_mangle)]
pub fn chunks(x: &[u8]) -> core::str::Utf8Chunks<'_> {
    x.utf8_chunks()
}
pub struct Wrap<'a>(&'a [u16]);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn wrap(x: &[u16]) -> Wrap<'_> {
    Wrap(x)
}
#[unsafe(no_mangle)]
pub fn last(x: &[u16]) -> u16 {
    let w = wrap(x);
    w.0[1]
}
#[repr(C)]
pub struct Small<T: ?Sized> {
    flag: u8,
    data: T,
}
#[unsafe(no_mangle)]
pub fn empty(x: &mut Small<[u16; 0]>) -> &mut Small<[u16]> {
    x
}
static PAIRS: &[u8; 8] = b"abcdefgh";
#[unsafe(no_mangle)]
pub fn table_read(i: usize) -> u8 {
    PAIRS[i & 7]
}

#[repr(C)]
pub struct Prefix(u32, [u8]);

#[unsafe(no_mangle)]
pub fn prefix(x: &Prefix) -> &Prefix {
    x
}

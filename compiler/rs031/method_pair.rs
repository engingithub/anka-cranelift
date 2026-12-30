#![no_std]
pub trait Buffer {
    fn len(&self) -> usize;
    fn reserve(&mut self, n: usize) -> bool;
    fn resize(&mut self, n: usize);
    fn append(&mut self, x: &[u8]);
}

#[repr(C)]
pub struct Writer<'a> {
    pub marker: usize,
    pub buffer: &'a mut dyn Buffer,
}

#[unsafe(no_mangle)]
pub fn length(w: &Writer<'_>) -> usize {
    w.buffer.len()
}

#[unsafe(no_mangle)]
pub fn pad(w: &mut Writer<'_>, n: usize) {
    if w.buffer.len() < n {
        w.buffer.resize(n);
    }
}

#[unsafe(no_mangle)]
pub fn append(w: &mut Writer<'_>, x: &[u8]) {
    w.buffer.append(x);
}
#[unsafe(no_mangle)]
pub fn getter(x: &usize) -> usize {
    *x
}
#[unsafe(no_mangle)]
pub fn setter(x: &mut usize, n: usize) {
    *x = n;
}
#[unsafe(no_mangle)]
pub fn count(x: &mut usize, bytes: &[u8]) {
    *x = bytes.len();
}

#[cfg(wrong_type)]
pub trait Wrong {
    fn address(&self) -> *const u8;
}
#[cfg(wrong_type)]
#[repr(C)]
pub struct Other<'a> {
    pub marker: usize,
    pub buffer: &'a mut dyn Wrong,
}
#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn address(w: &Other<'_>) -> *const u8 {
    w.buffer.address()
}

#[unsafe(no_mangle)]
pub fn append_literal(w: &mut Writer<'_>) {
    w.buffer.append(b"table");
}

#[unsafe(no_mangle)]
pub fn append_direct(w: &mut dyn Buffer, bytes: &[u8]) {
    w.append(bytes);
}

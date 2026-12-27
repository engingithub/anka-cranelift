#![no_std]
use core::{
    ptr::NonNull,
    str::{Utf8Chunk, Utf8Chunks},
};
#[unsafe(no_mangle)]
pub fn mapped(chunks: Utf8Chunks<'_>) -> impl Iterator<Item = usize> + '_ {
    chunks.map(|chunk: Utf8Chunk<'_>| chunk.valid().len())
}
#[unsafe(no_mangle)]
pub fn table<'a>(x: NonNull<[&'a str]>) -> *mut [&'a str] {
    x.as_ptr()
}
#[unsafe(no_mangle)]
pub fn relay<'a>(x: NonNull<[&'a str]>) -> *mut [&'a str] {
    table(x)
}

// A caller-controlled count must not extend the original table.
#[unsafe(no_mangle)]
pub fn retag<'a>(x: *mut [&'a str], n: usize) -> *mut [&'a str] {
    unsafe { core::mem::transmute((x as *mut &str, n)) }
}

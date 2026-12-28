#![no_std]
use core::sync::atomic::{Ordering::*, *};
#[unsafe(no_mangle)]
pub fn add(p: &AtomicUsize, v: usize) -> usize {
    p.fetch_add(v, Relaxed)
}
#[unsafe(no_mangle)]
pub fn cas(p: &AtomicUsize, x: usize, y: usize) -> Result<usize, usize> {
    p.compare_exchange(x, y, AcqRel, Acquire)
}
#[unsafe(no_mangle)]
pub fn load(p: &AtomicUsize) -> usize {
    p.load(Acquire)
}
#[unsafe(no_mangle)]
pub fn store(p: &AtomicUsize, x: usize) {
    p.store(x, Release)
}
#[unsafe(no_mangle)]
pub fn bar() {
    fence(SeqCst)
}
#[unsafe(no_mangle)]
pub fn flag(p: &AtomicBool, v: bool) -> bool {
    p.fetch_nand(v, SeqCst)
}
#[unsafe(no_mangle)]
pub fn ptr(p: &AtomicPtr<u8>, x: *mut u8) -> *mut u8 {
    p.swap(x, SeqCst)
}

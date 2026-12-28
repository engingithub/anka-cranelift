#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]
use core::intrinsics::{self, AtomicOrdering as A};
extern crate alloc;
use alloc::sync::Arc;
use core::sync::atomic::{Ordering::*, *};
#[unsafe(no_mangle)]
pub fn add(p: &AtomicUsize, v: usize) -> usize {
    p.fetch_add(v, Relaxed)
}
#[unsafe(no_mangle)]
pub fn clone_arc(p: &Arc<usize>) -> Arc<usize> {
    Arc::clone(p)
}
#[unsafe(no_mangle)]
pub fn flag(p: &AtomicBool, v: bool) -> bool {
    p.fetch_nand(v, SeqCst)
}
#[unsafe(no_mangle)]
pub fn ptr(p: &AtomicPtr<u8>, x: *mut u8) -> *mut u8 {
    p.swap(x, SeqCst)
}
#[unsafe(no_mangle)]
pub fn cas(p: &AtomicUsize, x: usize, y: usize) -> bool {
    unsafe { intrinsics::atomic_cxchg::<usize, { A::AcqRel }, { A::Acquire }>(p.as_ptr(), x, y).1 }
}
#[unsafe(no_mangle)]
pub fn load(p: &AtomicUsize) -> usize {
    unsafe { intrinsics::atomic_load::<usize, { A::Acquire }>(p.as_ptr()) }
}
#[unsafe(no_mangle)]
pub fn store(p: &AtomicUsize, x: usize) {
    unsafe { intrinsics::atomic_store::<usize, { A::Release }>(p.as_ptr(), x) }
}
#[unsafe(no_mangle)]
pub fn sub(p: &AtomicUsize) -> usize {
    p.fetch_sub(1, Release)
}
#[unsafe(no_mangle)]
pub fn ptr_cas(p: &AtomicPtr<u8>, x: *mut u8, y: *mut u8) -> bool {
    unsafe { intrinsics::atomic_cxchg::<_, { A::SeqCst }, { A::SeqCst }>(p.as_ptr(), x, y).1 }
}
#[unsafe(no_mangle)]
pub fn ptr_set(p: &AtomicPtr<u8>, x: *mut u8) {
    unsafe { intrinsics::atomic_store::<_, { A::Release }>(p.as_ptr(), x) }
}
#[unsafe(no_mangle)]
pub fn half(p: &AtomicU16) -> u16 {
    p.fetch_add(2, Relaxed)
}
#[unsafe(no_mangle)]
pub fn word(p: &AtomicI32) -> i32 {
    p.fetch_min(-9, SeqCst)
}
#[unsafe(no_mangle)]
pub fn barrier() {
    unsafe { intrinsics::atomic_fence::<{ A::SeqCst }>() }
}
#[unsafe(no_mangle)]
pub fn shift(a: &AtomicPtr<u8>, n: usize) -> *mut u8 {
    a.fetch_ptr_add(n, SeqCst)
}
#[unsafe(no_mangle)]
pub fn clear(a: &AtomicPtr<u8>) -> *mut u8 {
    a.swap(core::ptr::null_mut(), SeqCst)
}
#[unsafe(no_mangle)]
pub fn observed(p: &AtomicPtr<u8>, x: *mut u8, y: *mut u8) -> Result<*mut u8, *mut u8> {
    let (old, ok) = unsafe {
        intrinsics::atomic_cxchgweak::<_, { A::AcqRel }, { A::Acquire }>(p.as_ptr(), x, y)
    };
    if ok { Ok(old) } else { Err(old) }
}

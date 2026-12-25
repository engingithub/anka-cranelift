#![no_std]
extern crate alloc;
use alloc::alloc::{Layout, alloc, alloc_zeroed, dealloc};

#[unsafe(no_mangle)]
pub fn roundtrip(value: u64) -> u64 {
    let layout = Layout::new::<u64>();
    unsafe {
        let p = alloc(layout).cast::<u64>();
        if p.is_null() {
            return 1;
        }
        *p = value;
        let got = *p;
        let extra = alloc(layout);
        if !extra.is_null() {
            dealloc(extra, layout);
        }
        dealloc(p.cast(), layout);
        let q = alloc_zeroed(layout).cast::<u64>();
        if q.is_null() {
            return 2;
        }
        let fresh = *q;
        dealloc(q.cast(), layout);
        if fresh == 0 { got } else { 3 }
    }
}

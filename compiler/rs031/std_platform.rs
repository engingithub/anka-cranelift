// Type-check a consumer of the guest std metadata before every std
// monomorphization can be emitted as Anka64 code.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;

thread_local! {
    static LOCAL: Cell<usize> = Cell::new(0);
}

pub fn check() {
    LOCAL.with(|c| c.set(1));
    let _ = HashMap::<usize, usize>::new();
    let layout = Layout::from_size_align(32, 64).unwrap();
    unsafe {
        let p = System.alloc_zeroed(layout);
        if !p.is_null() {
            System.dealloc(p, layout);
        }
    }
}

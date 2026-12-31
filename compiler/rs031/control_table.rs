#![no_std]
use core::ptr::NonNull;

#[repr(transparent)]
pub struct Tag(u8);

#[repr(C)]
pub struct Table {
    ctrl: NonNull<u8>,
    bucket_mask: usize,
    growth_left: usize,
    items: usize,
}

struct Group(u64);

impl Group {
    #[inline(never)]
    unsafe fn load_aligned(p: *const Tag) -> Self {
        Self(unsafe { p.cast::<u64>().read() })
    }
}

#[repr(C)]
pub struct Scan {
    ctrl: NonNull<u8>,
    group: u64,
    offset: usize,
    items: usize,
}

impl Table {
    #[unsafe(no_mangle)]
    pub unsafe fn ctrl(&self, index: usize) -> *mut Tag {
        unsafe { self.ctrl.as_ptr().add(index).cast() }
    }

    #[unsafe(no_mangle)]
    pub unsafe fn scan(&self) -> Scan {
        unsafe {
            let ctrl = NonNull::new_unchecked(self.ctrl(0).cast::<u8>());
            Scan {
                group: Group::load_aligned(ctrl.as_ptr().cast()).0,
                offset: 0,
                ctrl,
                items: self.items,
            }
        }
    }
}

#[repr(align(8))]
struct Empty([u8; 8]);

const EMPTY: Table = Table {
    ctrl: unsafe { NonNull::new_unchecked(Empty([255; 8]).0.as_ptr().cast_mut()) },
    bucket_mask: 0,
    growth_left: 0,
    items: 0,
};

#[unsafe(no_mangle)]
pub fn empty_scan() -> Scan {
    unsafe { EMPTY.scan() }
}

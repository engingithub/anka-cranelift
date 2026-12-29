#![feature(core_intrinsics)]
#![allow(internal_features)]
#![no_std]

#[repr(C)]
pub struct Entry {
    pub ptr: core::ptr::NonNull<u8>,
    pub count: usize,
}

#[repr(C, u64)]
pub enum Choice {
    Integer([usize; 2]),
    Pointer(Entry),
}

// The linked test also presents a stale tag in the integer arm.
// The generated code must reject that arm before reading the pair.
#[unsafe(no_mangle)]
pub unsafe fn read_entry(x: &mut Choice) -> Entry {
    unsafe {
        core::ptr::read(
            core::intrinsics::arith_offset(x as *mut Choice as *mut u8, 8) as *const Entry,
        )
    }
}

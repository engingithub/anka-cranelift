#![no_std]
use core::ptr::NonNull;

#[repr(transparent)]
pub struct Tag(pub u8);

#[repr(C)]
pub struct Window {
    data: NonNull<u8>,
    len: usize,
    spare: usize,
    items: usize,
}

impl Window {
    #[inline(never)]
    fn count(&self) -> usize {
        self.len
    }

    #[unsafe(no_mangle)]
    pub unsafe fn bytes(&mut self) -> &mut [Tag] {
        unsafe { core::slice::from_raw_parts_mut(self.data.as_ptr().cast(), self.count()) }
    }
}

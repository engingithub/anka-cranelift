#![no_std]
use core::ptr::NonNull;

#[repr(transparent)]
struct Tag(u8);

struct Group(u64);

impl Group {
    #[inline(never)]
    unsafe fn load(ptr: *const Tag) -> Self {
        Group(unsafe { core::ptr::read_unaligned(ptr.cast()) })
    }
}

#[repr(C)]
struct Probe {
    pos: usize,
    stride: usize,
}

#[repr(C)]
pub struct Table {
    ctrl: NonNull<u8>,
    bucket_mask: usize,
    probe_seq: Probe,
    group: Group,
    tag_hash: Tag,
}

impl Table {
    #[unsafe(no_mangle)]
    pub unsafe fn probe(&mut self) -> Option<usize> {
        let index = self.probe_seq.pos;
        let ptr = unsafe { self.ctrl.as_ptr().add(index).cast() };
        self.group = unsafe { Group::load(ptr) };
        Some(self.group.0 as usize)
    }
}

#[unsafe(no_mangle)]
pub fn reserve_word() -> core::mem::MaybeUninit<u64> {
    core::mem::MaybeUninit::uninit()
}

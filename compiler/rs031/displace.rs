#![no_std]
#[repr(C)]
pub struct Token(pub u64, pub *const u8);
#[repr(C)]
pub struct Item(pub u64, pub Token);
#[unsafe(no_mangle)]
pub unsafe fn step(p: *const Item, n: usize) -> *const Item {
    unsafe { p.add(n) }
}
#[unsafe(no_mangle)]
pub unsafe fn field(p: *const Item) -> *const Token {
    unsafe { core::ptr::addr_of!((*p).1) }
}

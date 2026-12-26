#![no_std]
#[repr(C)]
pub struct Packet {
    before: u8,
    body: [u8; 6],
    after: u8,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn byte(p: *mut usize) -> *mut u8 {
    p.cast()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn word(p: *mut u8) -> *mut usize {
    p.cast()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn wide(p: *const u8) -> *const u32 {
    p.cast()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn read(a: &[u8; 6]) -> u8 {
    a[5]
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn edit(a: &mut [u8; 6], x: u8) {
    a[5] = x;
}
#[unsafe(no_mangle)]
pub fn packet(x: u8) -> u32 {
    let mut p = Packet {
        before: 7,
        body: [1, 2, 3, 4, 5, 6],
        after: 9,
    };
    edit(&mut p.body, x);
    (p.before as u32) << 16 | (read(&p.body) as u32) << 8 | p.after as u32
}
#[unsafe(no_mangle)]
pub fn through(x: usize) -> usize {
    let mut y = x;
    let ptr = byte(&mut y);
    unsafe {
        *ptr = 37;
    }
    y
}
#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn at(s: &mut [u8], i: usize) -> u8 {
    let p = byte(word(s.as_mut_ptr().wrapping_add(i)));
    unsafe {
        *p = 81;
        *p
    }
}
#[unsafe(no_mangle)]
pub unsafe fn load(s: &[u8]) -> u32 {
    unsafe { *wide(s.as_ptr()) }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub unsafe fn update_field(body: &mut [u8; 6], i: usize) -> u8 {
    unsafe { at(body, i) }
}
#[unsafe(no_mangle)]
pub unsafe fn guarded(i: usize) -> u32 {
    let mut p = Packet {
        before: 7,
        body: [1, 2, 3, 4, 5, 6],
        after: 9,
    };
    unsafe {
        update_field(&mut p.body, i);
    }
    (p.before as u32) << 16 | (p.body[5] as u32) << 8 | p.after as u32
}

#![no_std]
#[unsafe(no_mangle)]
pub fn pack_result(x: u32, err: u8) -> Result<u32, u8> {
    if err != 0 { Err(err) } else { Ok(x) }
}
#[unsafe(no_mangle)]
pub fn vol_float(x: f32) -> f32 {
    unsafe { core::ptr::read_volatile(&x) }
}
#[unsafe(no_mangle)]
pub fn vol_pair(x: u32, y: u32) -> u64 {
    vol_inner(x, y)
}
#[track_caller]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn vol_inner(mut x: u32, y: u32) -> u64 {
    unsafe {
        let before = core::ptr::read_volatile(&x);
        core::ptr::write_volatile(&mut x, y);
        ((before as u64) << 32) | core::ptr::read_volatile(&x) as u64
    }
}

#[unsafe(no_mangle)]
pub fn vol_sites(mut x: u32, y: u32) -> u64 {
    unsafe {
        let before = core::ptr::read_volatile(&x);
        core::ptr::write_volatile(&mut x, y);
        ((before as u64) << 32) | core::ptr::read_volatile(&x) as u64
    }
}

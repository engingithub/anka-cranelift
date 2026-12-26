#![no_std]

#[unsafe(no_mangle)]
pub unsafe fn byte(i: usize) -> u8 {
    const TABLE: &[u8; 5] = &[0, 10, 30, 50, 255];
    unsafe { *TABLE.as_ptr().add(i) }
}
#[unsafe(no_mangle)]
pub unsafe fn word(i: usize) -> u32 {
    const TABLE: &[u32; 3] = &[0xabcde, 0, 0x12345678];
    unsafe { *TABLE.as_ptr().add(i) }
}
#[unsafe(no_mangle)]
pub unsafe fn wide_word(i: usize) -> u64 {
    const TABLE: &[u128; 2] = &[0, 0x123456789abcdef01122334455667788];
    unsafe { (*TABLE.as_ptr().add(i) >> 64) as u64 }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn extract(x: Option<&f32>) -> &f32 {
    x.unwrap()
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn extract_mut(x: Option<&mut u64>) -> &mut u64 {
    x.unwrap()
}
#[unsafe(no_mangle)]
pub fn array(x: Option<&[u32; 3]>) -> &[u32; 3] {
    x.unwrap()
}

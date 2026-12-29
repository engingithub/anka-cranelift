#![no_std]

#[unsafe(no_mangle)]
pub fn slice_residue(data: &[u8]) -> usize {
    let ptr = data.as_ptr();
    let null = (ptr as usize == 0) as usize;
    (ptr as usize) % core::mem::align_of::<u64>() + null
}

#[cfg(runtime_divisor)]
#[unsafe(no_mangle)]
pub fn arbitrary(data: &[u8], n: usize) -> usize {
    (data.as_ptr() as usize) % n
}

#![no_std]
#[repr(C)]
pub struct Row {
    ptr: *const u8,
    flag: u8,
    data: [u8; 4],
}

#[unsafe(no_mangle)]
pub fn copy_bytes(row: &Row) -> u32 {
    u32::from_le_bytes(row.data)
}

#[cfg(padding)]
#[repr(C)]
pub struct Padded {
    ptr: *const u8,
    first: u8,
    second: u16,
}

#[cfg(padding)]
#[unsafe(no_mangle)]
pub unsafe fn gap(row: &Padded) -> u32 {
    // Compile-only rejection. The four-byte copy would include padding.
    let bytes = unsafe { *(&raw const row.first as *const [u8; 4]) };
    u32::from_le_bytes(bytes)
}

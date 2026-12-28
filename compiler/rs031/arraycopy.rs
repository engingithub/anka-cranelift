#![no_std]

#[unsafe(no_mangle)]
pub fn copy2(x: &[u8]) -> Result<[u8; 2], core::array::TryFromSliceError> {
    <[u8; 2]>::try_from(x)
}

#[unsafe(no_mangle)]
pub fn copy4(x: &[u8]) -> Result<[u8; 4], core::array::TryFromSliceError> {
    <[u8; 4]>::try_from(x)
}

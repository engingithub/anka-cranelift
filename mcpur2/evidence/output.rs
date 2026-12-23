#![no_std]
pub(crate) const OUTPUT_BYTES: usize = 65536;
pub(crate) const IO_CHUNK: usize = 4096;
#[unsafe(no_mangle)]
pub extern "C" fn output_fits(used: usize, count: u64) -> bool {
    used <= OUTPUT_BYTES && count <= IO_CHUNK as u64 && count <= (OUTPUT_BYTES - used) as u64
}

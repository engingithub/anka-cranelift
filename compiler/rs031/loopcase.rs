#![no_std]
#[unsafe(no_mangle)]
pub fn countdown(mut n: u32, limit: u32) -> Option<u64> {
    loop {
        if n == limit {
            return None;
        }
        if n == 0 {
            return Some(limit as u64);
        }
        n = n.wrapping_sub(1);
    }
}

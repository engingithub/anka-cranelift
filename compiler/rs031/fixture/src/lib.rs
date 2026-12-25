#![no_std]
#[unsafe(no_mangle)]
pub fn main(value: u64) -> u64 {
    let p = &value;
    let _ = helper::inspect(p);
    *p
}

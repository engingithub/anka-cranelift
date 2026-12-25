#![no_std]

#[inline(never)]
pub fn inspect(p: &u64) -> u64 {
    *p
}

pub mod other {
    pub fn choose(flag: bool, a: u64, b: u64) -> u64 {
        if flag { a } else { b }
    }
}

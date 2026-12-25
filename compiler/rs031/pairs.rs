#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn make(x: i8, y: u64) -> (i8, u64) {
    (x, y)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn take(p: (i8, u64)) -> u64 {
    (p.0 as u64) ^ p.1
}
#[unsafe(no_mangle)]
pub fn route(x: i8, y: u64) -> u64 {
    take(make(x, y))
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn optional(x: i8, flag: bool) -> Option<i8> {
    if flag { Some(x) } else { None }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn unwrap_pair(x: Option<i8>) -> i64 {
    match x {
        Some(n) => n as i64,
        None => 1000,
    }
}

#[unsafe(no_mangle)]
pub fn choose_pair(x: i8, flag: bool) -> i64 {
    unwrap_pair(optional(x, flag))
}

#[unsafe(no_mangle)]
pub fn words(x: (u64, u64)) -> (u64, u64) {
    (x.1, x.0)
}

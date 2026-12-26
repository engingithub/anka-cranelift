#![no_std]
#[inline(never)]
#[unsafe(no_mangle)]
pub fn text(s: *const str) -> *const str {
    s
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn raw_bytes(s: *const [u8]) -> *const [u8] {
    s
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn words(s: *mut [u32]) -> *mut [u32] {
    s
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn forward(s: *mut [u32]) -> *mut [u32] {
    words(s)
}
#[unsafe(no_mangle)]
pub fn main() -> u64 {
    let s = text("Élan");
    let b = raw_bytes(s as *const [u8]);
    b.len() as u64
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn unpack(x: Option<(u32, u32)>) -> u32 {
    match x {
        Some((a, b)) => a ^ b,
        None => 123,
    }
}
#[unsafe(no_mangle)]
pub fn choose(x: u32, y: u32) -> u32 {
    let p = if x == 0 { None } else { Some((x, y)) };
    unpack(p)
}
#[unsafe(no_mangle)]
pub fn missing() -> u32 {
    unpack(None)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub unsafe fn window(s: *const [u8], start: usize, n: usize) -> *const [u8] {
    unsafe { core::ptr::slice_from_raw_parts((s as *const u8).add(start), n) }
}

pub enum Message {
    Idle,
    Count(u64),
    Pair(u64, u64),
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn decode(m: Message) -> u64 {
    match m {
        Message::Idle => 13,
        Message::Count(n) => n,
        Message::Pair(a, b) => a ^ b,
    }
}
#[unsafe(no_mangle)]
pub fn send(kind: u64, x: u64) -> u64 {
    let m = if kind == 0 {
        Message::Idle
    } else if kind == 1 {
        Message::Count(x)
    } else {
        Message::Pair(kind, x)
    };
    decode(m)
}

#![no_std]

#[repr(C)]
pub struct Pair(pub u64, pub u64);
#[repr(C, u8)]
pub enum Event {
    Empty,
    Value(Pair),
    Other(u32),
}

#[inline(never)]
fn borrow(e: &mut Event) -> Option<&mut Pair> {
    match e {
        Event::Value(p) => Some(p),
        _ => None,
    }
}
#[inline(never)]
fn shared(e: &Event) -> Option<&Pair> {
    match e {
        Event::Value(p) => Some(p),
        _ => None,
    }
}
#[inline(never)]
fn change(p: &mut Pair) -> u64 {
    p.1 += p.0;
    p.1
}
#[inline(never)]
fn inspect(p: &Pair) -> u64 {
    p.1
}
#[unsafe(no_mangle)]
pub fn advance(e: &mut Event) -> u64 {
    match borrow(e) {
        Some(p) => change(p),
        None => 77,
    }
}
#[unsafe(no_mangle)]
pub fn read(e: &Event) -> u64 {
    match shared(e) {
        Some(p) => inspect(p),
        None => 88,
    }
}
#[unsafe(no_mangle)]
pub fn field(x: Option<&mut Pair>) -> u64 {
    match x {
        Some(p) => {
            p.1 += 1;
            p.1
        }
        None => 99,
    }
}

#[repr(C)]
pub struct Mark {
    active: bool,
    data: [u8; 3],
}
#[inline(never)]
fn niche(x: &mut Option<Mark>) -> Option<&mut Mark> {
    match x {
        Some(m) => Some(m),
        None => None,
    }
}
#[inline(never)]
fn bump(x: &mut Mark) -> u64 {
    x.data[2] += 1;
    x.data[2] as u64
}
#[unsafe(no_mangle)]
pub fn tagged(x: &mut Option<Mark>) -> u64 {
    match niche(x) {
        Some(m) => bump(m),
        None => 55,
    }
}
#[unsafe(no_mangle)]
pub unsafe fn require(x: Option<&mut Pair>) -> u64 {
    let p: &mut Pair = unsafe { core::mem::transmute(x) };
    change(p)
}

pub enum Single {
    Value(Pair),
}
#[inline(never)]
fn only(e: &mut Single) -> Option<&mut Pair> {
    let Single::Value(p) = e;
    Some(p)
}
#[unsafe(no_mangle)]
pub fn single(e: &mut Single) -> u64 {
    match only(e) {
        Some(p) => change(p),
        None => 101,
    }
}

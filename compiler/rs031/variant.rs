#![no_std]

#[repr(C, u8)]
pub enum Packet {
    Empty,
    Number(u64),
    Link(*const u8),
    Links(Links),
    Words([u64; 4]),
    Tuple((u64, u64, u64)),
}

pub struct Factory;

#[repr(C)]
pub struct Adapter<'a> {
    pub state: &'a mut u64,
    pub visitor: &'a mut Factory,
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn number(_: &mut Factory, value: u64) -> Packet {
    Packet::Number(value)
}

#[unsafe(no_mangle)]
pub fn forward(adapter: &mut Adapter<'_>, value: u64) -> Packet {
    number(adapter.visitor, value)
}

#[repr(C)]
pub struct Links {
    pub value: u64,
    pub link: *const u8,
    pub other: u64,
}

#[unsafe(no_mangle)]
pub fn links(input: Links) -> Packet {
    Packet::Links(input)
}
#[unsafe(no_mangle)]
pub fn choose(n: u64, p: *const u8) -> Packet {
    if n == 0 {
        Packet::Link(p)
    } else {
        Packet::Number(n)
    }
}
#[unsafe(no_mangle)]
pub fn niche(x: &[u8]) -> Result<(&[u8], usize), &u8> {
    Ok((x, 7))
}

#[unsafe(no_mangle)]
pub fn projected(n: u64, p: *const u8) -> Packet {
    if n == 0 {
        Packet::Link(p)
    } else {
        Packet::Tuple((n, 13, 27))
    }
}

#[repr(C)]
pub struct Root {
    entry: Option<(&'static u8, usize)>,
    size: usize,
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn initial_size() -> usize {
    31
}

#[unsafe(no_mangle)]
pub fn empty_root() -> Root {
    Root {
        entry: None,
        size: initial_size(),
    }
}

#[repr(transparent)]
pub struct Name([u8]);

#[repr(C, u8)]
pub enum Entry<'a> {
    Empty,
    Name(&'a Name),
    Other(&'a [u8]),
}

#[unsafe(no_mangle)]
pub fn entry_name(entry: Entry<'_>) -> Option<&Name> {
    match entry {
        Entry::Name(name) => Some(name),
        _ => None,
    }
}

#![no_std]
#[repr(C)]
pub struct Packet<'a> {
    pub data: &'a u64,
    pub count: u32,
}
use core::ptr::NonNull;
#[inline(never)]
unsafe fn fields(p: NonNull<Packet<'_>>) -> u64 {
    let packet = unsafe { p.as_ref() };
    *packet.data + packet.count as u64
}
#[unsafe(no_mangle)]
pub fn read_packet(x: &Packet<'_>) -> u64 {
    let p = NonNull::from_ref(x);
    unsafe { fields(p) }
}
#[unsafe(no_mangle)]
pub fn raw_field(x: &Packet<'_>) -> u32 {
    let p = NonNull::from_ref(x);
    unsafe { (*p.as_ptr()).count }
}
#[unsafe(no_mangle)]
pub fn choice(x: Option<core::num::NonZeroU32>) -> Result<core::num::NonZeroU32, u8> {
    x.ok_or(42)
}
#[inline(never)]
fn consume(v: Option<[u16; 3]>) -> u64 {
    match v {
        Some([a, b, c]) => a as u64 + b as u64 + c as u64,
        None => 99,
    }
}
#[unsafe(no_mangle)]
pub fn select(x: u16) -> u64 {
    consume(if x == 0 { None } else { Some([x, 11, 13]) })
}

#[inline(never)]
fn absent() -> Option<core::net::Ipv4Addr> {
    None
}
#[unsafe(no_mangle)]
pub fn octets(x: u32) -> Option<core::net::Ipv4Addr> {
    if x == 0 {
        return absent();
    }
    Some(core::net::Ipv4Addr::new(x as u8, 11, 13, 17))
}

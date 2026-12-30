#![no_std]
#[repr(transparent)]
pub struct Name([u8]);
#[repr(transparent)]
pub struct Other([u8]);
#[repr(C, u8)]
pub enum Choice<'a> {
    #[cfg(wrong_type)]
    Name(&'a Other),
    #[cfg(not(wrong_type))]
    Name(&'a Name),
    Other(&'a [u8]),
    Default,
}
#[inline(never)]
fn fallback<'a>(s: &'a [u8]) -> &'a Name {
    unsafe { &*(s as *const [u8] as *const Name) }
}
#[unsafe(no_mangle)]
pub fn os_choice(c: Choice<'_>) -> &Name {
    match c {
        #[cfg(wrong_type)]
        Choice::Name(s) => unsafe { &*(s as *const Other as *const Name) },
        #[cfg(not(wrong_type))]
        Choice::Name(s) => s,
        Choice::Other(_) | Choice::Default => fallback(b".."),
    }
}

#[repr(C)]
pub struct Named<'a> {
    choice: Choice<'a>,
    raw: &'a Name,
}

#[unsafe(no_mangle)]
pub fn os_raw<'a>(p: &Named<'a>) -> &'a Name {
    p.raw
}

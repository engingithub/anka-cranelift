#![no_std]

#[derive(PartialEq)]
#[repr(u8)]
pub enum Segment<'a> {
    Root = 6,
    Parent = 8,
    Name(Wrap<'a>) = 9,
}

#[unsafe(no_mangle)]
pub fn tag_const(c: &Segment<'_>) -> bool {
    *c != Segment::Root
}

#[cfg(escape)]
#[unsafe(no_mangle)]
pub fn tag_const_escape() -> &'static Segment<'static> {
    &Segment::Root
}

pub struct Wrap<'a>(&'a [u8], &'a [u8], &'a [u8]);

impl PartialEq for Wrap<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.1.len() == other.1.len()
            && self.2.len() == other.2.len()
    }
}

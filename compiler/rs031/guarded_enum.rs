#![no_std]

#[repr(C, u8)]
pub enum Segment<'a> {
    Root,
    Current,
    Parent,
    Name(&'a [u8]),
}

#[inline(never)]
pub fn peek<'a>(p: &'a Segment<'a>, present: usize) -> Option<&'a Segment<'a>> {
    if present == 0 { None } else { Some(p) }
}

#[cfg(not(wrong_type))]
type Selected<'a> = Segment<'a>;

// The same physical fields cannot establish the consumer's Rust type.
#[cfg(wrong_type)]
#[repr(C, u8)]
pub enum Selected<'a> {
    Root,
    Current,
    Parent,
    Name(&'a [u8]),
}

#[inline(never)]
fn classify(p: &Selected<'_>) -> usize {
    match p {
        Selected::Root => 41,
        Selected::Current => 42,
        _ => 43,
    }
}

#[unsafe(no_mangle)]
pub fn select_segment(p: &Segment<'_>, present: usize) -> usize {
    match peek(p, present) {
        Some(s @ Segment::Root) | Some(s @ Segment::Current) => {
            #[cfg(wrong_type)]
            let s = unsafe { &*(s as *const Segment<'_> as *const Selected<'_>) };
            classify(s)
        }
        Some(Segment::Parent) => 7,
        Some(Segment::Name(_)) => 8,
        None => 9,
    }
}

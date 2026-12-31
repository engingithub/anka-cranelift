#![no_std]

#[derive(PartialEq)]
#[repr(u8)]
pub enum Entry<'a> {
    One(&'a [u8]),
    Two(&'a [u8], &'a [u8]),
    Byte(u8),
}

#[unsafe(no_mangle)]
pub fn enum_eq(a: &Entry<'_>, b: &Entry<'_>) -> bool {
    a == b
}

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn wrong(a: &Entry<'_>, b: &Entry<'_>) -> bool {
    match (a, b) {
        (Entry::One(x), Entry::One(y)) => unsafe {
            PartialEq::eq(
                &core::mem::transmute::<&&[u8], &&str>(x),
                &core::mem::transmute::<&&[u8], &&str>(y),
            )
        },
        _ => false,
    }
}

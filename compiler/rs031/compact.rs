#![no_std]

#[repr(C)]
pub struct Field(pub &'static u8, pub usize);

impl PartialEq for Field {
    #[inline(never)]
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}

#[repr(C)]
pub struct Parent(pub Field, pub usize);

#[unsafe(no_mangle)]
pub fn compare(a: &Parent, b: &Parent) -> bool {
    PartialEq::eq(&&a.0, &&b.0)
}

#[cfg(wrong_type)]
#[repr(C)]
pub struct Other(pub &'static u8, pub usize);

#[cfg(wrong_type)]
#[unsafe(no_mangle)]
pub fn mismatch(a: &(Other, usize), b: &Parent) -> bool {
    PartialEq::eq(
        unsafe { core::mem::transmute::<&&Other, &&Field>(&&a.0) },
        &&b.0,
    )
}

#[derive(PartialEq)]
pub enum Choice {
    First(Field),
    Second(Field),
}

#[unsafe(no_mangle)]
pub fn compare_choice(a: &Choice, b: &Choice) -> bool {
    a == b
}

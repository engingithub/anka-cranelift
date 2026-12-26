#![no_std]
#![feature(f16, f128)]

#[unsafe(no_mangle)]
#[inline(never)]
pub fn digit(value: &u8) -> bool {
    matches!(*value, b'0'..=b'9')
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn less(x: &u16, y: &u16) -> bool {
    *x < *y
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn change(x: &mut u128, y: u128) {
    *x = y;
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn echo(c: &char) -> &char {
    c
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn unicode(flag: bool, x: &char, y: &char) -> char {
    if flag { *echo(x) } else { *y }
}

#[unsafe(no_mangle)]
pub fn compare(x: u16, y: u16) -> bool {
    less(&x, &y)
}

#[unsafe(no_mangle)]
pub fn swap(mut x: u128, y: u128) -> u128 {
    change(&mut x, y);
    x
}

#[unsafe(no_mangle)]
pub fn letter(x: char, y: char, flag: bool) -> char {
    unicode(flag, &x, &y)
}

#[unsafe(no_mangle)]
pub fn byte(x: u8) -> bool {
    digit(&x)
}

macro_rules! reader {
    ($name:ident, $ty:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(value: &$ty) -> $ty {
            *value
        }
    };
}

reader!(sign, i8);
reader!(truth, bool);
reader!(half, f16);
reader!(single, f32);
reader!(double, f64);
reader!(quad, f128);
reader!(wide, i128);

#[unsafe(no_mangle)]
#[inline(never)]
pub fn control(x: &u8) -> bool {
    matches!(*x, 0..=31 | 127)
}

#[unsafe(no_mangle)]
pub fn control_byte(x: u8) -> bool {
    control(&x)
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn select<'a>(a: &'a char, b: &'a char, flag: bool) -> &'a char {
    if flag { a } else { b }
}

#[unsafe(no_mangle)]
pub fn pick(a: char, b: char, flag: bool) -> char {
    *select(&a, &b, flag)
}

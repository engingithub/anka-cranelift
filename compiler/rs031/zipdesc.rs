#![no_std]
use core::{
    fmt::Debug,
    iter::{Zip, zip},
    slice::Iter,
};
type Pair<'a> = Zip<Iter<'a, &'a str>, Iter<'a, &'a dyn Debug>>;
#[unsafe(no_mangle)]
pub fn make_zip<'a>(x: &'a [&'a str], y: &'a [&'a dyn Debug]) -> Pair<'a> {
    zip(x, y).into_iter()
}
#[unsafe(no_mangle)]
pub fn advance_zip<'a>(i: &mut Pair<'a>) -> Option<(&'a &'a str, &'a &'a dyn Debug)> {
    i.next()
}

#![no_std]
use core::{iter::Copied, slice::Iter};

#[unsafe(no_mangle)]
pub fn take(it: &mut Copied<Iter<'_, *const ()>>) -> Option<*const ()> {
    it.next()
}

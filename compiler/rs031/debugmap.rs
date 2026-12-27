#![no_std]
#![feature(debug_closure_helpers)]
use core::fmt::{Debug, DebugMap};

#[unsafe(no_mangle)]
pub fn map_key(b: &mut DebugMap<'_, '_>, value: &dyn Debug) {
    b.key_with(move |f| value.fmt(f));
}

#[unsafe(no_mangle)]
pub fn map_value(b: &mut DebugMap<'_, '_>, value: &dyn Debug) {
    b.value_with(move |f| value.fmt(f));
}

// A promoted slice descriptor points to the actual byte table.
#[unsafe(no_mangle)]
pub fn hex_digit(index: usize) -> u8 {
    const DIGITS: &[u8] = b"0123456789abcdef";
    if index < DIGITS.len() {
        DIGITS[index]
    } else {
        0
    }
}

// The core radix formatters build their digit buffers with this constructor.
#[unsafe(no_mangle)]
pub fn digit_byte(value: u8) -> u8 {
    let _byte = core::mem::MaybeUninit::<u8>::uninit();
    value
}

#![no_std]
#![feature(debug_closure_helpers)]
use core::fmt::{Debug, DebugStruct, Formatter, Result};

unsafe extern "Rust" {
    fn emit_debug(value: &dyn Debug, f: &mut Formatter<'_>) -> Result;
    fn emit_pointer(value: &*const u8, f: &mut Formatter<'_>) -> Result;
}

#[unsafe(no_mangle)]
pub fn field_debug(b: &mut DebugStruct<'_, '_>, value: &dyn Debug) {
    b.field_with("name", move |f| unsafe { emit_debug(value, f) });
}

#[unsafe(no_mangle)]
pub fn field_pointer(b: &mut DebugStruct<'_, '_>, value: &*const u8) {
    b.field_with("name", move |f| unsafe { emit_pointer(value, f) });
}

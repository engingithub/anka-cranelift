#![no_std]
#[unsafe(no_mangle)]
pub fn escape(s: &str) -> core::str::EscapeDebug<'_> {
    s.escape_debug()
}

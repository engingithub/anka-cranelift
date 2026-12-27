#![no_std]

// The printable prefix used by EscapeAscii's Display implementation.
#[unsafe(no_mangle)]
pub fn printable_prefix(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|&&b| b >= 0x20 && b <= 0x7e && b != b'\\' && b != b'\'' && b != b'"')
        .count()
}

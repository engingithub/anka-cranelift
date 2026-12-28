#![no_std]
#![feature(formatting_options)]
use core::fmt::{Formatter, FormattingOptions, Write};

#[unsafe(no_mangle)]
pub fn with_options<'a>(f: &'a mut Formatter<'_>, opts: FormattingOptions) -> Formatter<'a> {
    f.with_options(opts)
}
#[unsafe(no_mangle)]
pub fn create<'a>(opts: FormattingOptions, w: &'a mut dyn Write) -> Formatter<'a> {
    opts.create_formatter(w)
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn prefix(_f: &mut Formatter<'_>, sign: Option<char>, p: Option<&str>) -> usize {
    let extra = if let Some(c) = sign { c as usize } else { 0 };
    match p {
        Some(x) => x.len() + extra + 1,
        None => extra,
    }
}
#[unsafe(no_mangle)]
pub fn relay(f: &mut Formatter<'_>, enabled: bool, s: &str) -> usize {
    let opt = if enabled { Some(s) } else { None };
    prefix(f, None, opt)
}
#[unsafe(no_mangle)]
pub fn present(enabled: bool, s: &str) -> bool {
    let opt = if enabled { Some(s) } else { None };
    opt.is_some()
}

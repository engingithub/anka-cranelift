#![no_std]
use core::{any::Any, fmt};
#[unsafe(no_mangle)]
pub fn debug(_: &(dyn Any + Send), f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("Any").finish_non_exhaustive()
}
#[unsafe(no_mangle)]
pub fn pass(x: &(dyn Any + Send), f: &mut fmt::Formatter<'_>) -> fmt::Result {
    debug(x, f)
}
#[unsafe(no_mangle)]
pub fn others(f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let _ = f.debug_list().finish();
    let _ = f.debug_map().finish();
    let _ = f.debug_set().finish();
    f.debug_tuple("T").finish()
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn identity(x: &dyn Any) -> &dyn Any {
    x
}
#[unsafe(no_mangle)]
pub fn relay(x: &dyn Any) -> &dyn Any {
    identity(x)
}

#[repr(transparent)]
pub struct Flag(pub u32);

impl fmt::Debug for Flag {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 42 {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect_debug(_: &dyn fmt::Debug, _: &mut fmt::Formatter<'_>) -> fmt::Result {
    Ok(())
}

#[unsafe(no_mangle)]
pub fn erase_debug(x: &Flag, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    inspect_debug(x, f)
}

struct Empty;
#[unsafe(no_mangle)]
pub fn empty_any() -> &'static (dyn Any + Send) {
    &Empty
}

pub struct Writer(pub u64);
impl fmt::Write for Writer {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        Ok(())
    }
    fn write_char(&mut self, _: char) -> fmt::Result {
        Ok(())
    }
    fn write_fmt(&mut self, _: fmt::Arguments<'_>) -> fmt::Result {
        Ok(())
    }
}
#[inline(never)]
#[unsafe(no_mangle)]
pub fn inspect_write(_: &mut dyn fmt::Write) {}
#[unsafe(no_mangle)]
pub fn erase_write(w: &mut Writer) {
    inspect_write(w)
}

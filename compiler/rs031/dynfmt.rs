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

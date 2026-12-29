#![no_std]
#[repr(C)]
pub struct Section(usize, *const u8, usize, usize);
#[repr(u64)]
pub enum State {
    Empty,
    Ready(Section),
}
impl Drop for State {
    fn drop(&mut self) {}
}
#[repr(C)]
pub struct Builder(State, usize, usize);
#[inline(never)]
fn section(value: *const u8) -> Section {
    Section(7, value, 19, 23)
}
#[unsafe(no_mangle)]
pub fn install(builder: &mut Builder, value: *const u8) -> usize {
    if let State::Ready(_) = &builder.0 {
        return 0;
    }
    builder.0 = State::Ready(section(value));
    match &mut builder.0 {
        State::Ready(s) => s.0,
        _ => 0,
    }
}

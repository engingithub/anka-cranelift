#![no_std]

#[repr(C)]
pub struct State<'a>(usize, &'a [u8]);

#[inline(never)]
fn replace<'a>(field: &mut &'a [u8], next: &'a [u8]) -> usize {
    let n = field.len();
    *field = next;
    n
}

#[inline(never)]
fn read(field: &&[u8]) -> usize {
    match field.first() {
        Some(x) => field.len() + *x as usize,
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub fn advance<'a>(state: &mut State<'a>, next: &'a [u8]) -> usize {
    replace(&mut state.1, next) + read(&state.1) + state.0
}

#[repr(u8)]
pub enum Choice<'a> {
    Bytes(&'a [u8]),
    Other(&'a u8, usize),
}

#[unsafe(no_mangle)]
pub fn inspect_choice(value: &Choice<'_>) -> usize {
    match value {
        Choice::Bytes(field) => read(field),
        Choice::Other(_, _) => 9,
    }
}

pub struct Wrapper<'a>(&'a [u8]);

#[inline(never)]
fn inspect_wrapper(v: &Wrapper<'_>) -> usize {
    read(&v.0)
}

#[unsafe(no_mangle)]
pub fn optional_state(value: Option<&Wrapper<'_>>) -> usize {
    match value {
        Some(state) => inspect_wrapper(state),
        None => 77,
    }
}

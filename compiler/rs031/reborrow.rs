#![no_std]
#[inline(never)]
fn invoke(f: &mut impl FnMut() -> u64) -> u64 {
    f()
}
#[inline(never)]
fn wrap(f: &mut impl FnMut() -> u64) -> u64 {
    let mut inner = move || f() + 2;
    let mut outer = || inner() + 3;
    invoke(&mut outer) + invoke(&mut outer)
}
#[unsafe(no_mangle)]
pub fn recursive(x: &mut u64, k: u64) -> u64 {
    wrap(&mut move || {
        *x += k;
        *x
    })
}

#[repr(transparent)]
struct Cursor<'a>(Option<core::str::Chars<'a>>);
#[inline(never)]
fn clear(c: &mut Cursor<'_>) {
    c.0 = None;
}

#[repr(C)]
pub struct State<'a> {
    iter: Cursor<'a>,
    front: [u32; 5],
    back: [u32; 5],
}
#[inline(never)]
fn update(state: &mut [u32; 5]) -> u32 {
    state[4] += 1;
    state[4]
}
#[inline(never)]
fn advance(s: &mut State<'_>) -> u32 {
    clear(&mut s.iter);
    update(&mut s.front)
}
#[unsafe(no_mangle)]
pub fn receiver(s: &mut State<'_>) -> u32 {
    advance(s) + s.back[0]
}

#[inline(never)]
fn bind<'a>(state: &'a mut [u64; 2], f: &'a mut impl FnMut() -> u64) -> impl FnMut() -> u64 + 'a {
    move || {
        state[1] += f();
        state[1]
    }
}
#[inline(never)]
fn run(mut f: impl FnMut() -> u64) -> u64 {
    invoke(&mut f)
}
#[unsafe(no_mangle)]
pub fn pair_reborrow(x: &mut u64, k: u64) -> u64 {
    let mut state = [k, k];
    let mut add = move || {
        *x += k;
        *x
    };
    run(bind(&mut state, &mut add))
}

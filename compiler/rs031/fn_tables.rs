#![no_std]
extern crate alloc;
use alloc::boxed::Box;

#[inline(never)]
fn shared(bytes: &[u8], f: &dyn Fn(&[u8]) -> usize) -> usize {
    f(bytes)
}

#[inline(never)]
fn exclusive(f: &mut dyn FnMut(usize) -> usize, n: usize) -> usize {
    f(n)
}

fn count(bytes: &[u8]) -> usize {
    bytes.len()
}

#[unsafe(no_mangle)]
pub fn measure(bytes: &[u8]) -> usize {
    shared(bytes, &count)
}

#[unsafe(no_mangle)]
pub fn update(n: usize) -> usize {
    let mut total = 7usize;
    exclusive(
        &mut move |x| {
            total += x;
            total
        },
        n,
    )
}

#[cfg(altered)]
#[unsafe(no_mangle)]
pub fn changed(bytes: &[u8], f: &dyn Fn(&[u8]) -> usize) -> usize {
    f(bytes) + 1
}

#[inline(never)]
fn triple(bytes: &[u8], f: &dyn Fn(&[u8]) -> [usize; 3]) -> [usize; 3] {
    f(bytes)
}

fn expand(bytes: &[u8]) -> [usize; 3] {
    [1, 2, bytes.len()]
}

#[unsafe(no_mangle)]
pub fn packet(bytes: &[u8]) -> usize {
    triple(bytes, &expand)[2]
}

pub struct Empty;

#[inline(never)]
fn through(_marker: &Empty, bytes: &[u8]) -> usize {
    bytes.len()
}

#[unsafe(no_mangle)]
pub fn capture(bytes: &[u8], marker: Empty) -> usize {
    shared(bytes, &|b| through(&marker, b))
}

pub enum Choice {
    Default,
    Custom(Box<dyn Fn(usize) -> usize>),
}

fn add(n: usize) -> usize {
    n + 9
}

#[unsafe(no_mangle)]
pub fn choose(choice: Choice) -> Box<dyn Fn(usize) -> usize> {
    match choice {
        Choice::Default => Box::new(add),
        Choice::Custom(custom) => custom,
    }
}

#[inline(never)]
fn invoke(f: &dyn Fn(usize) -> usize, x: usize) -> usize {
    f(x)
}

#[inline(never)]
fn wrap(eq: impl Fn(usize) -> usize, x: usize) -> usize {
    invoke(&|n| eq(n), x)
}

#[unsafe(no_mangle)]
pub fn capture_pair(x: &[usize; 2]) -> usize {
    wrap(move |n| x[0] + n, 6)
}

#[unsafe(no_mangle)]
pub fn capture_array(x: &[usize; 3]) -> usize {
    wrap(move |n| x[1] + n, 8)
}

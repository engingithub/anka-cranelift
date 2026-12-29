#![no_std]
extern crate alloc;
use alloc::boxed::Box;
pub trait Sample {
    fn ready(&self) -> bool;
    fn read(&self, n: usize) -> usize;
    fn fill(&mut self, n: usize) -> [usize; 3];
    fn relay(&self, other: Box<dyn Sample>) -> Box<dyn Sample>;
}
#[unsafe(no_mangle)]
pub fn ready(b: &Box<dyn Sample>) -> bool {
    b.ready()
}
#[unsafe(no_mangle)]
pub fn read(b: &Box<dyn Sample>, n: usize) -> usize {
    b.read(n)
}
#[unsafe(no_mangle)]
pub fn fill(b: &mut Box<dyn Sample>, n: usize) -> [usize; 3] {
    b.fill(n)
}
#[unsafe(no_mangle)]
pub fn is_ready(x: &usize) -> bool {
    *x != 0
}
#[unsafe(no_mangle)]
pub fn plus(x: &usize, n: usize) -> usize {
    *x + n
}
#[unsafe(no_mangle)]
pub fn triple(x: &mut usize, n: usize) -> [usize; 3] {
    [*x, n, *x + n]
}
#[cfg(altered)]
#[unsafe(no_mangle)]
pub fn altered(b: &Box<dyn Sample>, n: usize) -> usize {
    b.read(n + 1)
}
#[unsafe(no_mangle)]
pub fn relay(b: &Box<dyn Sample>, other: Box<dyn Sample>) -> Box<dyn Sample> {
    b.relay(other)
}
#[unsafe(no_mangle)]
pub fn echo(_x: &usize, other: Box<dyn Sample>) -> Box<dyn Sample> {
    other
}

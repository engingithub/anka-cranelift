#![no_std]
pub fn identity(x: u64) -> u64 {
    x
}
pub fn rejected(x: fn(u64) -> u64) -> u64 {
    x(1)
}
pub fn another(x: fn(u64) -> u64) -> u64 {
    x(2)
}
pub fn caller() -> u64 {
    rejected(identity)
}
pub fn read(x: &u64) -> u64 {
    *x
}

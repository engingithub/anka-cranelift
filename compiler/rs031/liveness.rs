#![no_std]
#[inline(never)]
fn invoke<F: Fn(&u32) -> bool>(f: &F, x: &u32) -> bool {
    f(x)
}
#[unsafe(no_mangle)]
pub fn check(x: u32) -> bool {
    invoke(&|&n| n != 0, &x)
}

// Generate 255 additions in one block without overflow checks.
macro_rules! four {
    ($e:expr) => {
        ($e) + ($e) + ($e) + ($e)
    };
}
#[unsafe(no_mangle)]
pub fn pressure(x: u64, mut y: u64) -> u64 {
    let mut z = x;
    while y != 0 {
        z = four!(four!(four!(four!(z)))) + x;
        y -= 1;
    }
    z
}

#![no_std]
#[unsafe(no_mangle)]
pub fn udiv(x: u128, y: u128) -> u128 {
    x / y
}
#[unsafe(no_mangle)]
pub fn urem(x: u128, y: u128) -> u128 {
    x % y
}
#[unsafe(no_mangle)]
pub fn sdiv(x: i128, y: i128) -> i128 {
    x / y
}
#[unsafe(no_mangle)]
pub fn srem(x: i128, y: i128) -> i128 {
    x % y
}
#[unsafe(no_mangle)]
pub fn lookup(i: usize) -> u8 {
    const TAB: [u8; 8] = [1, 11, 13, 7, 9, 3, 5, 15];
    TAB[i]
}
#[unsafe(no_mangle)]
pub fn lookup16(i: usize) -> u16 {
    const TAB: [u16; 4] = [1, 0x1234, 0xfeff, 7];
    TAB[i]
}
#[unsafe(no_mangle)]
pub fn lookup64(i: usize) -> u64 {
    const TAB: [u64; 2] = [1, 0xff123456789abcde];
    TAB[i]
}

// Test-only C providers. Repeated subtraction keeps the oracle independent
// of the operators under test. The runner supplies small quotients.
#[unsafe(no_mangle)]
pub extern "C" fn __udivti3(a: u128, y: u128) -> u128 {
    let mut x = a;
    let mut q = 0u128;
    while x >= y {
        x -= y;
        q += 1;
    }
    q
}
#[unsafe(no_mangle)]
pub extern "C" fn __umodti3(a: u128, y: u128) -> u128 {
    let mut x = a;
    while x >= y {
        x -= y;
    }
    x
}
#[unsafe(no_mangle)]
pub extern "C" fn __divti3(x: i128, y: i128) -> i128 {
    let q = __udivti3(
        (if x < 0 { -x } else { x }) as u128,
        (if y < 0 { -y } else { y }) as u128,
    ) as i128;
    if (x < 0) != (y < 0) { -q } else { q }
}
#[unsafe(no_mangle)]
pub extern "C" fn __modti3(x: i128, y: i128) -> i128 {
    let r = __umodti3(
        (if x < 0 { -x } else { x }) as u128,
        (if y < 0 { -y } else { y }) as u128,
    ) as i128;
    if x < 0 { -r } else { r }
}

// Match the out-of-line helper in core's slice alignment calculation.
#[unsafe(no_mangle)]
pub const fn gcd_words(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd_words(b, a % b) }
}

#[unsafe(no_mangle)]
pub fn countdown(n: usize) -> usize {
    if n == 0 { 42 } else { countdown(n - 1) }
}

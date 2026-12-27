#![no_std]

#[inline(never)]
#[unsafe(no_mangle)]
pub fn pack(x: u64) -> [u64; 10] {
    [x, 1, 2, 3, 4, 5, 6, 7, 8, x + 1]
}

#[inline(never)]
#[unsafe(no_mangle)]
pub fn borrow(x: &u64) -> &u64 {
    x
}

#[unsafe(no_mangle)]
pub fn pressure(x: u64) -> u64 {
    let keep = pack(x);
    let p = borrow(&x);
    let y = x + 2;
    let mut total = 0;
    macro_rules! six {
        () => {
            total += pack(*borrow(&y))[9];
            total += pack(*borrow(&y))[9];
            total += pack(*borrow(&y))[9];
            total += pack(*borrow(&y))[9];
            total += pack(*borrow(&y))[9];
            total += pack(*borrow(&y))[9];
        };
    }
    // 43 live ranges of 80 bytes plus 43 protected borrow results exceed
    // 255 units without reuse. Keep the first of each live to the end.
    six!();
    six!();
    six!();
    six!();
    six!();
    six!();
    six!();
    total + keep[0] + *p
}

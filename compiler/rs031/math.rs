#![no_std]
#![feature(core_intrinsics)]
#![allow(internal_features)]
// Isolate CLIF division from Rust panic formatting. The harness supplies
// nonzero divisors and excludes signed division overflow for Rust inputs.
macro_rules! division {
    ($name:ident, $t:ty, $op:ident) => {
        /// # Safety
        /// The divisor must be nonzero and the quotient representable.
        #[unsafe(no_mangle)]
        pub unsafe fn $name(x: $t, y: $t) -> $t {
            unsafe { core::intrinsics::$op(x, y) }
        }
    };
}
division!(ud, u16, unchecked_div);
division!(ur, u16, unchecked_rem);
division!(sd, i8, unchecked_div);
division!(sr, i64, unchecked_rem);

#[unsafe(no_mangle)]
pub fn mix(x: i16, y: i16) -> i16 {
    let z = if x < y {
        x.wrapping_sub(y)
    } else {
        x.wrapping_add(y)
    };
    z.wrapping_mul(3)
}
#[unsafe(no_mangle)]
pub fn rotate_bits(x: u32, y: u32) -> u32 {
    x.wrapping_shl(y) ^ x.wrapping_shr(y)
}
#[unsafe(no_mangle)]
pub fn shift_signed(x: i32, y: u32) -> i32 {
    x.wrapping_shr(y)
}
#[unsafe(no_mangle)]
pub fn full(x: u64, y: u64) -> u64 {
    x.wrapping_mul(y).wrapping_add(0xfedc_ba98_7654_3210)
}
#[unsafe(no_mangle)]
pub fn count(mut x: u64, mut y: u64) -> u64 {
    while y != 0 {
        x = x.wrapping_add(3);
        y = y.wrapping_sub(1);
    }
    x
}
macro_rules! compare {
    ($name:ident,$t:ty,$op:tt) => {
        #[unsafe(no_mangle)]
        pub fn $name(x:$t,y:$t)->bool{x $op y}
    }
}
compare!(eq,u64,==);
compare!(ne,u64,!=);
compare!(lt,i64,<);
compare!(le,i64,<=);
compare!(gt,i64,>);
compare!(ge,i64,>=);
compare!(ult,u64,<);
compare!(ule,u64,<=);
compare!(ugt,u64,>);
compare!(uge,u64,>=);

#[unsafe(no_mangle)]
pub fn guarded(bytes: &[u8]) -> u8 {
    if bytes.is_empty() {
        0
    } else {
        // SAFETY: the preceding test established that byte zero exists.
        unsafe { *bytes.as_ptr() }
    }
}

#[unsafe(no_mangle)]
pub fn big() -> u64 {
    131072
}

#[unsafe(no_mangle)]
pub fn plus(x: u64) -> u64 {
    x.wrapping_add(1)
}

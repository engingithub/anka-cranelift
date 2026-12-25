#![no_std]
#![feature(f16, f128)]

macro_rules! cases {
    ($t:ty,$u:ty,$neg:ident,$abs:ident,$copy:ident,$cmp:ident,$class:ident,$bits:ident,$from:ident,$category:ident) => {
        #[unsafe(no_mangle)]
        pub fn $neg(x: $t) -> $t {
            -x
        }
        #[unsafe(no_mangle)]
        pub fn $abs(x: $t) -> $t {
            x.abs()
        }
        #[unsafe(no_mangle)]
        pub fn $copy(x: $t, y: $t) -> $t {
            x.copysign(y)
        }
        #[unsafe(no_mangle)]
        pub fn $bits(x: $t) -> $u {
            x.to_bits()
        }
        #[unsafe(no_mangle)]
        pub fn $from(x: $u) -> $t {
            <$t>::from_bits(x)
        }
        #[unsafe(no_mangle)]
        pub fn $category(x: $t) -> u32 {
            use core::num::FpCategory::*;
            match x.classify() {
                Zero => 1,
                Subnormal => 2,
                Normal => 3,
                Infinite => 4,
                Nan => 5,
            }
        }
        #[unsafe(no_mangle)]
        pub fn $cmp(x: $t, y: $t) -> u32 {
            (x == y) as u32
                | (((x != y) as u32) << 1)
                | (((x < y) as u32) << 2)
                | (((x <= y) as u32) << 3)
                | (((x > y) as u32) << 4)
                | (((x >= y) as u32) << 5)
        }
        #[unsafe(no_mangle)]
        pub fn $class(x: $t) -> u32 {
            x.is_nan() as u32
                | ((x.is_infinite() as u32) << 1)
                | ((x.is_finite() as u32) << 2)
                | ((x.is_normal() as u32) << 3)
                | ((x.is_subnormal() as u32) << 4)
                | ((x.is_sign_negative() as u32) << 5)
                | ((x.is_sign_positive() as u32) << 6)
        }
    };
}
cases!(
    f16, u16, neg16, abs16, copy16, cmp16, class16, bits16, from16, category16
);
cases!(
    f32, u32, neg32, abs32, copy32, cmp32, class32, bits32, from32, category32
);
cases!(
    f64, u64, neg64, abs64, copy64, cmp64, class64, bits64, from64, category64
);
cases!(
    f128,
    u128,
    neg128,
    abs128,
    copy128,
    cmp128,
    class128,
    bits128,
    from128,
    category128
);

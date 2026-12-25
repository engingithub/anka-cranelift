#![no_std]
#![feature(f16, f128)]
use core::num::NonZero;

macro_rules! numbers {
    ($t:ty,$nz:ident,$opt:ident,$via:ident,$h:ident,$s:ident,$d:ident,$q:ident) => {
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $nz(x: NonZero<$t>) -> NonZero<$t> {
            x
        }
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $opt(x: Option<NonZero<$t>>) -> Option<NonZero<$t>> {
            x
        }
        #[unsafe(no_mangle)]
        pub fn $via(x: $t) -> $t {
            match $opt(NonZero::new(x)) {
                Some(v) => $nz(v).get(),
                None => 17,
            }
        }
        #[unsafe(no_mangle)]
        pub fn $h(x: $t) -> f16 {
            x as f16
        }
        #[unsafe(no_mangle)]
        pub fn $s(x: $t) -> f32 {
            x as f32
        }
        #[unsafe(no_mangle)]
        pub fn $d(x: $t) -> f64 {
            x as f64
        }
        #[unsafe(no_mangle)]
        pub fn $q(x: $t) -> f128 {
            x as f128
        }
    };
}
numbers!(i8, nzi8, opti8, viai8, hi8, si8, di8, qi8);
numbers!(i16, nzi16, opti16, viai16, hi16, si16, di16, qi16);
numbers!(i32, nzi32, opti32, viai32, hi32, si32, di32, qi32);
numbers!(i64, nzi64, opti64, viai64, hi64, si64, di64, qi64);
numbers!(i128, nzi128, opti128, viai128, hi128, si128, di128, qi128);
numbers!(
    isize, nzisize, optisize, viaisize, hisize, sisize, disize, qisize
);
numbers!(u8, nzu8, optu8, viau8, hu8, su8, du8, qu8);
numbers!(u16, nzu16, optu16, viau16, hu16, su16, du16, qu16);
numbers!(u32, nzu32, optu32, viau32, hu32, su32, du32, qu32);
numbers!(u64, nzu64, optu64, viau64, hu64, su64, du64, qu64);
numbers!(u128, nzu128, optu128, viau128, hu128, su128, du128, qu128);
numbers!(
    usize, nzusize, optusize, viausize, husize, susize, dusize, qusize
);

macro_rules! floats {
    ($t:ty,$pass:ident,$relay:ident) => {
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn $pass(x: $t) -> $t {
            x
        }
        #[unsafe(no_mangle)]
        pub fn $relay(x: $t) -> $t {
            $pass(x)
        }
    };
}
floats!(f16, pass16, relay16);
floats!(f32, pass32, relay32);
floats!(f64, pass64, relay64);
floats!(f128, pass128, relay128);

#[inline(never)]
#[unsafe(no_mangle)]
pub fn mixed(x: f32, y: f64) -> (f64, f32) {
    (y, x)
}
#[unsafe(no_mangle)]
pub fn swap(x: f32, y: f64) -> (f64, f32) {
    mixed(x, y)
}

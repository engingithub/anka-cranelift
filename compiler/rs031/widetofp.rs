#![no_std]
#![feature(f16, f128)]
macro_rules! probe {
    ($id:ident,$call:ident,$int:ty,$float:ty,$bits:ty) => {
        #[unsafe(no_mangle)]
        #[inline(never)]
        pub extern "C" fn $id(x: $int) -> $float {
            x as $float
        }
        #[unsafe(no_mangle)]
        pub fn $call(x: $int) -> $bits {
            $id(x).to_bits()
        }
    };
}
probe!(signed64, via64, i128, f64, u64);
probe!(unsigned32, via32, u128, f32, u32);
probe!(signed16, via16, i128, f16, u16);
probe!(unsigned128, via128, u128, f128, u128);

#![no_std]
macro_rules! count {
    ($name:ident,$t:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $t) -> u32 {
            x.count_ones()
        }
    };
}
count!(bits8, u8);
count!(bits16, u16);
count!(bits32, u32);
count!(bits64, u64);
count!(bits128, u128);
count!(bits_word, usize);
count!(signed8, i8);
count!(signed16, i16);
count!(signed32, i32);
count!(signed64, i64);
count!(signed128, i128);
count!(signed_word, isize);

macro_rules! reverse {
    ($name:ident, $t:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $t) -> $t {
            x.reverse_bits()
        }
    };
}
reverse!(rev8, u8);
reverse!(rev16, u16);
reverse!(rev32, u32);
reverse!(rev64, u64);
reverse!(rev128, u128);

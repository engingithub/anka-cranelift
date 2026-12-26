#![no_std]
#![feature(f16, f128)]

macro_rules! swap {
    ($name:ident,$t:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $t) -> $t {
            x.swap_bytes()
        }
    };
}
swap!(swap8, u8);
swap!(swap16, u16);
swap!(swap32, u32);
swap!(swap64, u64);
swap!(swap128, u128);
swap!(signed8, i8);
swap!(signed16, i16);
swap!(signed32, i32);
swap!(signed64, i64);
swap!(signed128, i128);

#[repr(i16)]
pub enum Direction {
    Left = -7,
    Right = 300,
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn direction(x: Direction) -> Direction {
    x
}
#[unsafe(no_mangle)]
pub fn signed_mode(x: Direction) -> i32 {
    direction(x) as i32
}

#[derive(Clone, Copy)]
pub enum Round {
    Nearest,
    Down,
    Up,
    Zero,
}
pub struct Status(pub u8);
pub struct Report<F> {
    pub value: F,
    pub status: Status,
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn choose(x: f128, y: f128, z: f128, m: Round) -> Report<f128> {
    let value = match m {
        Round::Nearest => x,
        Round::Down => y,
        _ => z,
    };
    Report {
        value,
        status: Status(m as u8),
    }
}
#[unsafe(no_mangle)]
#[inline(never)]
pub fn relay(x: f128, y: f128, z: f128, m: Round) -> Report<f128> {
    choose(x, y, z, m)
}

#[unsafe(no_mangle)]
pub fn extract(x: f128, y: f128, z: f128, m: Round) -> f128 {
    relay(x, y, z, m).value
}
#[unsafe(no_mangle)]
pub fn flags(x: f128, y: f128, z: f128, m: Round) -> u8 {
    relay(x, y, z, m).status.0
}

macro_rules! report {
    ($name:ident,$t:ty) => {
        #[unsafe(no_mangle)]
        pub fn $name(x: $t, s: u8) -> Report<$t> {
            Report {
                value: x,
                status: Status(s),
            }
        }
    };
}
report!(half, f16);
report!(single, f32);
report!(double, f64);
#[unsafe(no_mangle)]
#[inline(never)]
pub fn quad(x: f128, s: Status) -> Report<f128> {
    Report {
        value: x,
        status: s,
    }
}

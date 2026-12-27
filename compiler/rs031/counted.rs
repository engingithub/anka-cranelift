#![no_std]
use core::{iter::Enumerate, slice::Iter};
macro_rules! probe {
    ($step:ident,$pick:ident,$t:ty) => {
        #[unsafe(no_mangle)]
        #[inline(never)]
        pub fn $step<'a>(it: &mut Enumerate<Iter<'a, $t>>) -> Option<(usize, &'a $t)> {
            it.next()
        }
        #[unsafe(no_mangle)]
        pub fn $pick(s: &[$t], skip: usize) -> Option<(usize, &$t)> {
            let mut it = s.iter().enumerate();
            if skip != 0 {
                let _ = $step(&mut it);
            }
            $step(&mut it)
        }
    };
}
probe!(step8, pick8, u8);
probe!(step24, pick24, [u8; 3]);
probe!(step32, pick32, u32);
probe!(step64, pick64, u64);
#[unsafe(no_mangle)]
pub fn negate(x: i128) -> i128 {
    x.wrapping_neg()
}
#[unsafe(no_mangle)]
pub fn walk(s: &[u32]) -> usize {
    let mut x = 0;
    for (i, &a) in s.iter().enumerate() {
        x ^= i ^ (a as usize);
    }
    x
}

macro_rules! mutable {
    ($step:ident,$pick:ident,$t:ty) => {
        #[unsafe(no_mangle)]
        #[inline(never)]
        pub fn $step<'a>(
            it: &mut Enumerate<core::slice::IterMut<'a, $t>>,
        ) -> Option<(usize, &'a mut $t)> {
            it.next()
        }
        #[unsafe(no_mangle)]
        pub fn $pick(s: &mut [$t], skip: usize) -> Option<(usize, &mut $t)> {
            let mut it = s.iter_mut().enumerate();
            if skip != 0 {
                let _ = $step(&mut it);
            }
            $step(&mut it)
        }
    };
}
mutable!(advance8, select8, u8);
mutable!(advance24, select24, [u8; 3]);
mutable!(advance32, select32, u32);
mutable!(advance64, select64, u64);
mutable!(advance16, select16, u16);
mutable!(advance128, select128, u128);
#[unsafe(no_mangle)]
pub fn edit(s: &mut [u32]) -> usize {
    let mut it = s.iter_mut().enumerate();
    let Some((i, first)) = advance32(&mut it) else {
        return 0;
    };
    let Some((j, second)) = advance32(&mut it) else {
        return 1;
    };
    *second = 71;
    *first = 42;
    (i << 4) | j | 2
}

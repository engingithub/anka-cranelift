#![no_std]
use core::marker::PhantomData;

#[derive(Clone, Copy)]
pub union Character<const N: usize> {
    escape: [u8; N],
    literal: char,
}

#[repr(C)]
pub struct Escape {
    data: Character<10>,
    start: u8,
    end: u8,
    marker: PhantomData<char>,
}

#[inline(never)]
fn make(data: Character<10>) -> Escape {
    Escape {
        data,
        start: 0,
        end: 10,
        marker: PhantomData,
    }
}

#[inline(never)]
fn duplicate<const N: usize>(c: &Character<N>) -> Character<N> {
    *c
}

#[inline(never)]
fn marker(_: &PhantomData<char>) -> usize {
    1
}

#[inline(never)]
fn read(e: &Escape) -> usize {
    let copy = duplicate(&e.data);
    // SAFETY: this reader only receives the escape array variant.
    let bytes = unsafe { copy.escape };
    marker(&e.marker) + bytes[0] as usize * 256 + bytes[9] as usize
}

#[unsafe(no_mangle)]
pub fn escaped(x: usize) -> usize {
    let mut bytes = [0; 10];
    bytes[0] = b'\\';
    bytes[9] = x as u8;
    read(&make(Character { escape: bytes }))
}

#[unsafe(no_mangle)]
pub fn literal() -> usize {
    let c = Character::<4> { literal: 'λ' };
    // SAFETY: the copied member was initialized as a char.
    unsafe { duplicate(&c).literal as usize }
}

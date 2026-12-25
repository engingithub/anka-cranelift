#![no_std]
#![feature(f16, core_intrinsics)]
#![allow(internal_features, improper_ctypes_definitions)]

// Binary16 division with one round-to-nearest, ties-to-even step. Keep the
// exact remainder even when the result will have a subnormal significand.
#[unsafe(no_mangle)]
pub extern "C" fn __divhf3(x: f16, y: f16) -> f16 {
    let x = x.to_bits() as u32;
    let y = y.to_bits() as u32;
    let sign = (x ^ y) & 0x8000;
    let a = x & 0x7fff;
    let b = y & 0x7fff;
    if a > 0x7c00 || b > 0x7c00 || (a == 0 && b == 0) || (a == 0x7c00 && b == 0x7c00) {
        return f16::from_bits(0x7e00);
    }
    if a == 0x7c00 || b == 0 {
        return f16::from_bits((sign | 0x7c00) as u16);
    }
    if a == 0 || b == 0x7c00 {
        return f16::from_bits(sign as u16);
    }
    let ea = (a >> 10) as i32;
    let eb = (b >> 10) as i32;
    let ma = (a & 1023) | if ea == 0 { 0 } else { 1024 };
    let mb = (b & 1023) | if eb == 0 { 0 } else { 1024 };
    let sa = ma.leading_zeros() - 21;
    let sb = mb.leading_zeros() - 21;
    let na = ma << sa;
    let nb = mb << sb;
    let extra = (na < nb) as i32;
    let exponent = 15 + (if ea == 0 { 1 } else { ea }) - sa as i32 - (if eb == 0 { 1 } else { eb })
        + sb as i32
        - extra;
    if exponent >= 31 {
        return f16::from_bits((sign | 0x7c00) as u16);
    }
    if exponent < -10 {
        return f16::from_bits(sign as u16);
    }
    let shift = if exponent < 1 { 1 - exponent } else { 0 };
    let num = na << (10 + extra);
    let den = nb << shift;
    // SAFETY: nb is in 1024..=2047 and shift in 0..=11.
    let q = unsafe { core::intrinsics::unchecked_div(num, den) };
    let twice = (num - q * den) << 1;
    let round = (twice > den || (twice == den && q & 1 != 0)) as u32;
    // Adding the implicit bit carries into the exponent, including at
    // the normal/subnormal boundary and at overflow.
    let base = if exponent > 0 {
        ((exponent - 1) as u32) << 10
    } else {
        0
    };
    f16::from_bits((sign | (base + q + round)) as u16)
}

#![no_std]
#![feature(f16, f128)]
#![allow(improper_ctypes_definitions)]

// FP01 round-to-nearest, ties-to-even, with a canonical quiet NaN.
// Keep an exact double-word product through cancellation. Only the
// smaller operand loses bits during alignment. Jam them into bit zero.
macro_rules! shift_right {
    ($h:ident, $l:ident, $d:expr) => {{
        let mut d = $d;
        if d >= W {
            $l = $h | (($l != 0) as U);
            $h = 0;
            d = d - W;
        }
        if d >= W {
            $l = ($l != 0) as U;
        } else if d != 0 {
            let discarded = $l << (W - d);
            $l = ($l >> d) | ($h << (W - d)) | ((discarded != 0) as U);
            $h = $h >> d;
        }
    }};
}

macro_rules! product64 {
    ($a:expr, $b:expr) => {{
        let p = ($a as u128) * ($b as u128);
        (p as u64, (p >> 64) as u64)
    }};
}
include!("widen.rs");

macro_rules! fused {
    ($name:ident, $float:ty, $bits:ty, $word:ty, $frac:expr, $product:ident) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(x: $float, y: $float, z: $float) -> $float {
            type U = $word;
            const W: i32 = U::BITS as i32;
            const F: i32 = $frac;
            const SIGN: U = 1 << (<$bits>::BITS - 1);
            const UNIT: U = 1 << F;
            const INF: U = SIGN - UNIT;
            const BIAS: i32 = (INF >> (F + 1)) as i32;
            const NAN: U = INF | (UNIT >> 1);
            let x = x.to_bits() as U;
            let y = y.to_bits() as U;
            let z = z.to_bits() as U;
            let a = x & (SIGN - 1);
            let b = y & (SIGN - 1);
            let c = z & (SIGN - 1);
            let mut sign = (x ^ y) & SIGN;
            let opposite = sign != z & SIGN;
            if a > INF || b > INF || c > INF {
                return <$float>::from_bits(NAN as $bits);
            }
            if a == INF || b == INF {
                if a == 0 || b == 0 || (c == INF && opposite) {
                    return <$float>::from_bits(NAN as $bits);
                }
                return <$float>::from_bits((sign | INF) as $bits);
            }
            if c == INF || a == 0 || b == 0 {
                if c == 0 && opposite {
                    return <$float>::from_bits(0);
                }
                return <$float>::from_bits(z as $bits);
            }
            // Subnormals have exponent 1 and no implicit leading bit.
            let mut ax = a & (UNIT - 1);
            let mut by = b & (UNIT - 1);
            let mut cz = c & (UNIT - 1);
            let mut ex = (a >> F) as i32;
            let mut ey = (b >> F) as i32;
            let mut ez = (c >> F) as i32;
            if ex == 0 {
                ex = 1;
            } else {
                ax = ax | UNIT;
            }
            if ey == 0 {
                ey = 1;
            } else {
                by = by | UNIT;
            }
            if ez == 0 {
                ez = 1;
            } else {
                cz = cz | UNIT;
            }
            let dx = ax.leading_zeros() as i32;
            let dy = by.leading_zeros() as i32;
            // The leading product bit is at W-3 or W-2 of the high word.
            let (mut lo, mut hi) = $product!(ax << (dx - 1), by << dy);
            let mut e = ex + ey - BIAS + 2 * (W - 1 - F) - dx - dy;
            if cz != 0 {
                let dz = cz.leading_zeros() as i32;
                ez = ez + (W - 1 - F) - dz;
                let mut zh = cz << (dz - 2);
                let mut zl: U = 0;
                if ez > e {
                    shift_right!(hi, lo, ez - e);
                    e = ez;
                } else {
                    shift_right!(zh, zl, e - ez);
                }
                if opposite {
                    if hi < zh || (hi == zh && lo < zl) {
                        sign = sign ^ SIGN;
                        hi = zh - hi - ((zl < lo) as U);
                        lo = zl - lo;
                    } else {
                        hi = hi - zh - ((lo < zl) as U);
                        lo = lo - zl;
                    }
                } else {
                    let sum = lo + zl;
                    hi = hi + zh + ((sum < lo) as U);
                    lo = sum;
                }
            }
            if hi == 0 {
                if lo == 0 {
                    return <$float>::from_bits(0);
                }
                hi = lo;
                lo = 0;
                e = e - W;
            }
            // Normalize to bit W-1, including after near cancellation.
            let d = hi.leading_zeros() as i32;
            e = e + 2 - d;
            if d != 0 {
                hi = (hi << d) | (lo >> (W - d));
                lo = lo << d;
            }
            if e < 1 {
                shift_right!(hi, lo, 1 - e);
                e = 1;
            }
            if e > 2 * BIAS {
                return <$float>::from_bits((sign | INF) as $bits);
            }
            const SHIFT: i32 = W - 1 - F;
            const HALF: U = 1 << (SHIFT - 1);
            let tail = hi & (2 * HALF - 1);
            let top = hi >> SHIFT;
            let up = tail > HALF || (tail == HALF && (lo != 0 || top & 1 != 0));
            let bits = (((e - 1) as U) << F) + top + up as U;
            <$float>::from_bits((sign | bits) as $bits)
        }
    };
}
fused!(fmaf16, f16, u16, u64, 10, product64);
fused!(fmaf, f32, u32, u64, 23, product64);
fused!(fma, f64, u64, u64, 52, product64);
fused!(fmaf128, f128, u128, u128, 112, wide_product);

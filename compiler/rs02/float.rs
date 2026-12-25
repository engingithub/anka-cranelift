//! FP02. All inputs and outputs are ordinary scalar words.
use super::{Asm64, Cond, O, alu, patch};
use cranelift_codegen::ir::condcodes::FloatCC;

// R0 or R0:R1 holds x, R2 or R2:R3 holds the sign source.
pub(super) fn sign(a: &mut Asm64, op: O, bits: u32) {
    let hi = u8::from(bits == 128);
    alu::constant(a, 4, 1i64 << (bits.min(64) - 1));
    if op == O::Fneg {
        a.xor(hi, hi, 4);
    } else {
        // Toggle the sign only when the requested sign differs.
        if op == O::Fcopysign {
            a.xor(5, hi, hi + 2);
        } else {
            a.mov(5, hi);
        }
        a.and(5, 5, 4);
        a.xor(hi, hi, 5);
    }
}

// R0:R1 and R2:R3, low word first. For narrow formats the payload
// enters in the low register. Produce a canonical boolean in R0.
pub(super) fn compare(a: &mut Asm64, cc: FloatCC, bits: u32) -> Result<(), String> {
    use FloatCC::*;
    let (lt, eq, gt, un) = match cc {
        Ordered => (true, true, true, false),
        Unordered => (false, false, false, true),
        Equal => (false, true, false, false),
        NotEqual => (true, false, true, true),
        OrderedNotEqual => (true, false, true, false),
        UnorderedOrEqual => (false, true, false, true),
        LessThan => (true, false, false, false),
        LessThanOrEqual => (true, true, false, false),
        GreaterThan => (false, false, true, false),
        GreaterThanOrEqual => (false, true, true, false),
        UnorderedOrLessThan => (true, false, false, true),
        UnorderedOrLessThanOrEqual => (true, true, false, true),
        UnorderedOrGreaterThan => (false, false, true, true),
        UnorderedOrGreaterThanOrEqual => (false, true, true, true),
    };
    let exponent = match bits {
        16 => 5,
        32 => 8,
        64 => 11,
        128 => 15,
        _ => return Err("invalid float comparison width".into()),
    };
    let mut exits = Vec::new();
    let mut finish = |a: &mut Asm64, cond, value| {
        exits.push((a.here(), cond, value));
        a.bcc(cond, 0);
    };
    // Left-align each payload. Shift off the sign and fold any nonzero
    // low limb into the sticky bit to detect even a low-only NaN payload.
    alu::constant(a, 4, -1i64 << (64 - exponent));
    a.movi(5, 0);
    a.movi(6, 1);
    a.movi(7, 63);
    a.shl(8, 6, 7);
    for lo in [0, 2] {
        let hi = lo + 1;
        if bits < 128 {
            a.movi(9, (64 - bits) as i32);
            a.shl(hi, lo, 9);
            a.movi(lo, 0);
        }
        a.shl(9, hi, 6);
        if bits == 128 {
            a.cmpi(lo, 0);
            a.bcc(Cond::Eq, 2);
            a.or(9, 9, 6);
        }
        a.cmp(9, 4);
        finish(a, Cond::Ugt, un);
        a.or(5, 5, 9);
        // Unsigned sort key: complement negatives, flip the sign of positives.
        a.asr(9, hi, 7);
        if bits == 128 {
            a.xor(lo, lo, 9);
        }
        a.or(9, 9, 8);
        a.xor(hi, hi, 9);
    }
    a.cmpi(5, 0);
    finish(a, Cond::Eq, eq); // +0 == -0
    a.cmp(1, 3);
    if bits == 128 {
        a.bcc(Cond::Ne, 2);
        a.cmp(0, 2);
    }
    finish(a, Cond::Ult, lt);
    finish(a, Cond::Ugt, gt);
    let equal = a.here();
    a.movi(0, i32::from(eq));
    a.bcc(Cond::Al, 2);
    a.movi(0, i32::from(!eq));
    for (site, cond, value) in exits {
        patch(a, site, cond, if value == eq { equal } else { equal + 2 })?;
    }
    Ok(())
}

// FP05. Keep normalized significands in R0:R1 with the leading bit
// at bit 127. R8 is the sign and R9 the unbiased exponent. The shared
// two-limb shifts and CLZ use R2..R4 as scratch.
fn format(bits: u32) -> Result<(i32, i32), String> {
    match bits {
        16 => Ok((10, 15)),
        32 => Ok((23, 127)),
        64 => Ok((52, 1023)),
        128 => Ok((112, 16383)),
        _ => Err("invalid float conversion width".into()),
    }
}

fn branch(a: &mut Asm64, cond: Cond) -> (i32, Cond) {
    let site = a.here();
    a.bcc(cond, 0);
    (site, cond)
}

fn bind(a: &mut Asm64, (site, cond): (i32, Cond)) -> Result<(), String> {
    patch(a, site, cond, a.here())
}

fn literal(a: &mut Asm64, bits: u32, value: u128) {
    alu::constant(a, 0, value as i64);
    if bits == 128 {
        alu::constant(a, 1, (value >> 64) as i64);
    }
}

pub(super) fn convert(a: &mut Asm64, op: O, src: u32, dst: u32) -> Result<(), String> {
    let (frac, bias) = format(src)?;
    let ebits = src as i32 - frac - 1;
    if src != 128 {
        a.movi(2, 64 - src as i32);
        a.shl(1, 0, 2);
        a.movi(0, 0);
    }
    a.movi(2, 63);
    a.shr(8, 1, 2);
    a.movi(2, 1);
    a.shl(1, 1, 2);
    a.movi(2, 64 - ebits);
    a.shr(9, 1, 2);
    // Remove sign and exponent. For binary128 the low limb also
    // contributes to the fraction, including the NaN payload.
    a.movi(2, ebits);
    a.shl(1, 1, 2);
    a.movi(2, 1);
    a.shr(1, 1, 2);
    if src == 128 {
        a.movi(2, 64 - ebits);
        a.shr(3, 0, 2);
        a.or(1, 1, 3);
        a.movi(2, ebits);
        a.shl(0, 0, 2);
    }
    a.cmpi(9, 2 * bias + 1);
    let special = branch(a, Cond::Eq);
    a.cmpi(9, 0);
    let denormal = branch(a, Cond::Eq);
    a.movi(2, 1);
    a.movi(3, 63);
    a.shl(2, 2, 3);
    a.or(1, 1, 2);
    a.subi(9, 9, bias);
    let normal = branch(a, Cond::Al);

    bind(a, denormal)?;
    a.or(2, 0, 1);
    a.cmpi(2, 0);
    let zero = branch(a, Cond::Eq);
    a.mov(6, 0);
    a.mov(7, 1);
    alu::clz(a, 128)?;
    a.movi(9, 1 - bias);
    a.sub(9, 9, 0);
    a.mov(2, 0);
    a.mov(0, 6);
    a.mov(1, 7);
    alu::shift128(a, O::Ishl)?;
    bind(a, normal)?;
    let mut zeros = vec![zero];
    if matches!(op, O::FcvtToSintSat | O::FcvtToUintSat) {
        let signed = op == O::FcvtToSintSat;
        a.cmpi(9, 0);
        zeros.push(branch(a, Cond::Lt));
        a.cmpi(9, dst as i32 - i32::from(signed));
        let overflow = branch(a, Cond::Ge);
        a.movi(2, 127);
        a.sub(2, 2, 9);
        alu::shift128(a, O::Ushr)?;
        let finite = branch(a, Cond::Al);
        bind(a, special)?;
        a.or(2, 0, 1);
        a.cmpi(2, 0);
        zeros.push(branch(a, Cond::Ne)); // NaN
        bind(a, overflow)?;
        let max = u128::MAX >> (128 - dst + u32::from(signed));
        literal(a, dst, max);
        if signed {
            a.add(0, 0, 8); // magnitude of MIN is MAX + 1
            if dst == 128 {
                a.cmpi(0, 0);
                a.bcc(Cond::Ne, 2);
                a.addi(1, 1, 1);
            }
        }
        bind(a, finite)?;
        a.cmpi(8, 0);
        let positive = branch(a, Cond::Eq);
        if signed {
            a.movi(2, 0);
            a.sub(0, 2, 0);
            if dst == 128 {
                a.sub(1, 2, 1);
                a.cmpi(0, 0);
                a.bcc(Cond::Eq, 2);
                a.subi(1, 1, 1);
            }
        } else {
            zeros.push(branch(a, Cond::Al));
        }
        bind(a, positive)?;
        let done = branch(a, Cond::Al);
        for site in zeros {
            bind(a, site)?;
        }
        literal(a, dst, 0);
        bind(a, done)?;
        if dst < 64 {
            super::extend(a, 0, dst, signed);
        }
        return Ok(());
    }

    let (frac, bias) = format(dst)?;
    a.cmpi(9, bias);
    let overflow = branch(a, Cond::Gt);
    // Encode exponent minus one, since the implicit bit is included
    // in the rounded significand. Subnormals keep fewer fraction bits.
    a.addi(9, 9, bias - 1);
    a.movi(5, frac + 1);
    a.cmpi(9, 0);
    let full = branch(a, Cond::Ge);
    a.add(5, 5, 9);
    a.movi(9, 0);
    a.cmpi(5, 0);
    zeros.push(branch(a, Cond::Lt));
    let halfway = branch(a, Cond::Eq);
    bind(a, full)?;
    // Left shifting by the retained precision leaves guard and sticky
    // bits at full width. Round once, even for binary128 -> binary16.
    a.mov(6, 0);
    a.mov(7, 1);
    a.mov(2, 5);
    alu::shift128(a, O::Ishl)?;
    a.movi(2, 128);
    a.sub(2, 2, 5);
    a.mov(5, 0);
    a.mov(0, 6);
    a.mov(6, 1);
    a.mov(1, 7);
    alu::shift128(a, O::Ushr)?;
    let retained = branch(a, Cond::Al);
    bind(a, halfway)?;
    // No retained bits. Exactly half the least subnormal rounds to zero.
    a.mov(5, 0);
    a.mov(6, 1);
    literal(a, dst, 0);
    bind(a, retained)?;
    a.cmpi(6, 0);
    let down = branch(a, Cond::Ge);
    a.movi(2, 1);
    a.shl(6, 6, 2);
    a.and(2, 0, 2);
    a.or(6, 6, 5);
    a.or(6, 6, 2);
    a.cmpi(6, 0);
    let even = branch(a, Cond::Eq);
    a.addi(0, 0, 1);
    let hi = u8::from(dst == 128);
    if dst == 128 {
        a.cmpi(0, 0);
        a.bcc(Cond::Ne, 2);
        a.addi(1, 1, 1);
    }
    bind(a, even)?;
    bind(a, down)?;
    a.movi(2, frac % 64);
    a.shl(9, 9, 2);
    a.add(hi, hi, 9);
    let finite = branch(a, Cond::Al);
    bind(a, special)?;
    a.or(2, 0, 1);
    a.cmpi(2, 0);
    let nan = branch(a, Cond::Ne);
    bind(a, overflow)?;
    let inf = ((2 * bias + 1) as u128) << frac;
    literal(a, dst, inf);
    let infinity = branch(a, Cond::Al);
    for site in zeros {
        bind(a, site)?;
    }
    literal(a, dst, 0);
    bind(a, finite)?;
    bind(a, infinity)?;
    a.movi(2, (dst.min(64) - 1) as i32);
    a.shl(8, 8, 2);
    a.or(hi, hi, 8);
    let done = branch(a, Cond::Al);
    bind(a, nan)?;
    literal(a, dst, inf | (1 << (frac - 1)));
    bind(a, done)
}

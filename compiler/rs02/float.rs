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

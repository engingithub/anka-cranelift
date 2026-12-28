//! Integer operations on the low bits of scalar registers. CLIF integers
//! have a width. Signedness belongs to the operation that consumes them.
use super::{Asm64, Cond, O, extend};
use cranelift_codegen::ir::condcodes::IntCC;

pub(crate) fn constant(a: &mut Asm64, r: u8, x: i64) {
    if (-131072..=131071).contains(&x) {
        a.movi(r, x as i32);
        return;
    }
    // Build high to low with nonnegative 16-bit chunks.
    a.movi(r, (x >> 48) as i32);
    a.movi(9, 16);
    for shift in [32, 16, 0] {
        a.shl(r, r, 9);
        a.movi(11, ((x >> shift) & 65535) as i32);
        a.or(r, r, 11);
    }
}

pub(super) fn compare(a: &mut Asm64, cc: IntCC, bits: u32) {
    use IntCC::*;
    let cond = match cc {
        Equal => Cond::Eq,
        NotEqual => Cond::Ne,
        SignedLessThan => Cond::Lt,
        SignedGreaterThan => Cond::Gt,
        SignedLessThanOrEqual => Cond::Le,
        SignedGreaterThanOrEqual => Cond::Ge,
        UnsignedLessThan => Cond::Ult,
        UnsignedGreaterThan => Cond::Ugt,
        UnsignedLessThanOrEqual => Cond::Ule,
        UnsignedGreaterThanOrEqual => Cond::Uge,
    };
    let signed = matches!(cond, Cond::Lt | Cond::Gt | Cond::Le | Cond::Ge);
    extend(a, 0, bits, signed);
    extend(a, 1, bits, signed);
    a.cmp(0, 1);
    a.bcc(cond, 3);
    a.movi(0, 0);
    a.bcc(Cond::Al, 2);
    a.movi(0, 1);
}

pub(in super::super) fn binary(a: &mut Asm64, op: O, bits: u32) -> Result<(), String> {
    match op {
        O::Iadd | O::IaddImm => a.add(0, 0, 1),
        O::Isub => a.sub(0, 0, 1),
        O::IrsubImm => a.sub(0, 1, 0),
        O::Imul | O::ImulImm => a.mul(0, 0, 1),
        O::Umulhi | O::Smulhi if bits < 64 => {
            let signed = op == O::Smulhi;
            extend(a, 0, bits, signed);
            extend(a, 1, bits, signed);
            a.mul(0, 0, 1);
            a.movi(1, bits as i32);
            a.shr(0, 0, 1);
        }
        O::Umulhi | O::Smulhi => {
            if op == O::Smulhi {
                // Each negative operand subtracts 2^64 from its unsigned
                // value. Save the high-word correction before splitting.
                a.movi(4, 63);
                a.asr(8, 0, 4);
                a.and(8, 8, 1);
                a.asr(5, 1, 4);
                a.and(5, 5, 0);
                a.add(8, 8, 5);
            }
            // Base B=2^32. Split the inputs into (r2,r0) and (r3,r1).
            a.movi(4, 32);
            for r in 0..=1 {
                a.shr(r + 2, r, 4);
                a.shl(r, r, 4);
                a.shr(r, r, 4);
            }
            // Each cross product plus one limb fits a word. Accumulate
            // their carries independently to avoid losing the 65th bit.
            a.mul(5, 0, 1);
            a.shr(5, 5, 4);
            a.mul(6, 2, 1);
            a.add(6, 6, 5);
            a.shl(5, 6, 4);
            a.shr(5, 5, 4);
            a.mul(7, 0, 3);
            a.add(7, 7, 5);
            a.mul(0, 2, 3);
            for r in [6, 7] {
                a.shr(r, r, 4);
                a.add(0, 0, r);
            }
            if op == O::Smulhi {
                a.sub(0, 0, 8);
            }
        }
        O::Udiv | O::Urem | O::UdivImm | O::UremImm => {
            extend(a, 0, bits, false);
            extend(a, 1, bits, false);
            if matches!(op, O::Udiv | O::UdivImm) {
                a.udiv(0, 0, 1)
            } else {
                a.urem(0, 0, 1)
            }
        }
        O::Sdiv | O::Srem | O::SdivImm | O::SremImm => {
            extend(a, 0, bits, true);
            extend(a, 1, bits, true);
            if matches!(op, O::Sdiv | O::SdivImm) {
                if bits < 64 {
                    // Narrow MIN / -1 must fault just like the full-width
                    // operation. Map only this pair to the hardware overflow.
                    a.cmpi(1, -1);
                    a.bcc(Cond::Ne, 8);
                    a.movi(2, -1);
                    a.movi(3, (bits - 1) as i32);
                    a.shl(2, 2, 3);
                    a.cmp(0, 2);
                    a.bcc(Cond::Ne, 3);
                    a.movi(3, (64 - bits) as i32);
                    a.shl(0, 0, 3);
                }
                a.div(0, 0, 1);
            } else {
                // CLIF srem(MIN, -1) is zero. Anka's REM would trap.
                a.cmpi(1, -1);
                a.bcc(Cond::Ne, 2);
                a.movi(0, 0);
                a.rem(0, 0, 1);
            }
        }
        O::Band | O::BandImm => a.and(0, 0, 1),
        O::Bor | O::BorImm => a.or(0, 0, 1),
        O::Bxor | O::BxorImm => a.xor(0, 0, 1),
        O::Ishl
        | O::Ushr
        | O::Sshr
        | O::IshlImm
        | O::UshrImm
        | O::SshrImm
        | O::Rotl
        | O::Rotr
        | O::RotlImm
        | O::RotrImm => {
            a.movi(2, bits as i32 - 1);
            a.and(1, 1, 2);
            extend(a, 0, bits, matches!(op, O::Sshr | O::SshrImm));
            match op {
                O::Ishl | O::IshlImm => a.shl(0, 0, 1),
                O::Ushr | O::UshrImm => a.shr(0, 0, 1),
                O::Sshr | O::SshrImm => a.asr(0, 0, 1),
                _ => {
                    a.movi(2, bits as i32);
                    a.sub(2, 2, 1);
                    let (l, r) = if matches!(op, O::Rotl | O::RotlImm) {
                        (1, 2)
                    } else {
                        (2, 1)
                    };
                    a.shl(3, 0, l);
                    a.shr(0, 0, r);
                    a.or(0, 0, 3);
                }
            }
        }
        _ => return Err(format!("unsupported integer opcode {op}")),
    }
    extend(a, 0, bits, false);
    Ok(())
}

// Rotate the little-endian word pair r0:r1 by r2. Reversing the
// count modulo 128 turns a right rotate into a left rotate.
pub(in super::super) fn rotate128(a: &mut Asm64, right: bool) -> Result<(), String> {
    if right {
        a.movi(3, 0);
        a.sub(2, 3, 2);
    }
    a.movi(3, 127);
    a.and(2, 2, 3);
    a.cmpi(2, 64);
    let swap = a.here();
    a.bcc(Cond::Ult, 0);
    a.mov(3, 0);
    a.mov(0, 1);
    a.mov(1, 3);
    a.subi(2, 2, 64);
    super::patch(a, swap, Cond::Ult, a.here())?;
    // Zero and exact word swaps must not issue a shift by 64.
    a.cmpi(2, 0);
    let done = a.here();
    a.bcc(Cond::Eq, 0);
    a.movi(3, 64);
    a.sub(3, 3, 2);
    a.shl(4, 0, 2);
    a.shr(5, 1, 3);
    a.or(4, 4, 5);
    a.shl(1, 1, 2);
    a.shr(0, 0, 3);
    a.or(1, 1, 0);
    a.mov(0, 4);
    super::patch(a, done, Cond::Eq, a.here())
}

// Cross-word logical shifts used by Rust's funnel shift fallback.
// r2 holds the count. Split out whole-limb shifts before combining.
pub(super) fn shift128(a: &mut Asm64, op: O) -> Result<(), String> {
    if matches!(op, O::Rotl | O::Rotr | O::RotlImm | O::RotrImm) {
        return rotate128(a, matches!(op, O::Rotr | O::RotrImm));
    }
    let left = matches!(op, O::Ishl | O::IshlImm);
    let signed = matches!(op, O::Sshr | O::SshrImm);
    a.movi(3, 127);
    a.and(2, 2, 3);
    a.cmpi(2, 64);
    let small = a.here();
    a.bcc(Cond::Ult, 0);
    if left {
        a.mov(1, 0);
        a.movi(0, 0);
    } else {
        a.mov(0, 1);
        if signed {
            a.movi(3, 63);
            a.asr(1, 1, 3);
        } else {
            a.movi(1, 0);
        }
    }
    a.subi(2, 2, 64);
    super::patch(a, small, Cond::Ult, a.here())?;
    a.cmpi(2, 0);
    let done = a.here();
    a.bcc(Cond::Eq, 0);
    a.movi(3, 64);
    a.sub(3, 3, 2);
    if left {
        a.shr(4, 0, 3);
        a.shl(1, 1, 2);
        a.or(1, 1, 4);
        a.shl(0, 0, 2);
    } else {
        a.shl(4, 1, 3);
        a.shr(0, 0, 2);
        a.or(0, 0, 4);
        if signed {
            a.asr(1, 1, 2);
        } else {
            a.shr(1, 1, 2);
        }
    }
    super::patch(a, done, Cond::Eq, a.here())
}

// (x0 + B*x1)(y0 + B*y1) modulo B^2, B = 2^64.
// Unsigned high multiplication uses R0..R7. Keep the low product
// and cross terms in R9 and R8 until it finishes.
pub(super) fn mul128(a: &mut Asm64) -> Result<(), String> {
    a.mul(9, 0, 2);
    a.mul(8, 1, 2);
    a.mul(3, 0, 3);
    a.add(8, 8, 3);
    a.mov(1, 2);
    binary(a, O::Umulhi, 64)?;
    a.add(1, 0, 8);
    a.mov(0, 9);
    Ok(())
}

// Swap adjacent groups, starting at one bit for bitrev or one byte for bswap.
// CLIF lanes narrower than 64 bits may have arbitrary high bits.
pub(super) fn reverse(a: &mut Asm64, bits: u32, bitwise: bool) -> Result<(), String> {
    if !matches!(bits, 8 | 16 | 32 | 64 | 128) {
        return Err("invalid reversal width".into());
    }
    if bits < 64 {
        extend(a, 0, bits, false);
    }
    for (shift, mask) in [
        (1, 0x5555555555555555i64),
        (2, 0x3333333333333333),
        (4, 0x0f0f0f0f0f0f0f0f),
        (8, 0x00ff00ff00ff00ffi64),
        (16, 0x0000ffff0000ffff),
        (32, 0xffffffff),
    ] {
        if !bitwise && shift < 8 {
            continue;
        }
        if shift >= bits {
            break;
        }
        constant(a, 2, mask);
        a.movi(3, shift as i32);
        for r in 0..if bits == 128 { 2 } else { 1 } {
            a.and(4, r, 2);
            a.shl(4, 4, 3);
            a.shr(r, r, 3);
            a.and(r, r, 2);
            a.or(r, r, 4);
        }
    }
    if bits == 128 {
        a.mov(2, 0);
        a.mov(0, 1);
        a.mov(1, 2);
    }
    Ok(())
}

// Parallel population count. Sum adjacent bit groups, with both
// limbs sharing each mask. The result of CLIF popcnt.i128 is i128.
pub(super) fn popcnt(a: &mut Asm64, bits: u32) -> Result<(), String> {
    if !matches!(bits, 8 | 16 | 32 | 64 | 128) {
        return Err("invalid popcnt width".into());
    }
    let width = bits.min(64);
    extend(a, 0, width, false);
    let mut shift = 1;
    while shift < width {
        let mask = u64::MAX / ((1u64 << shift) + 1);
        constant(a, 2, mask as i64);
        a.movi(3, shift as i32);
        for reg in 0..=u8::from(bits == 128) {
            a.shr(4, reg, 3);
            a.and(4, 4, 2);
            a.and(reg, reg, 2);
            a.add(reg, reg, 4);
        }
        shift *= 2;
    }
    if bits == 128 {
        a.add(0, 0, 1);
        a.movi(1, 0);
    }
    Ok(())
}

// Count leading zeroes in R0 (R0:R1 for i128). Narrow inputs may
// have unrelated upper bits. Select the nonzero half at each step,
// accumulating skipped bits in R2. Zero skips every bit.
pub(super) fn clz(a: &mut Asm64, bits: u32) -> Result<(), String> {
    a.movi(2, 0);
    if bits == 128 {
        a.cmpi(1, 0);
        let low = a.here();
        a.bcc(Cond::Eq, 0);
        a.mov(0, 1);
        let ready = a.here();
        a.bcc(Cond::Al, 0);
        super::patch(a, low, Cond::Eq, a.here())?;
        a.movi(2, 64);
        super::patch(a, ready, Cond::Al, a.here())?;
    } else {
        extend(a, 0, bits, false);
    }
    let mut half = bits.min(64) / 2;
    while half != 0 {
        a.movi(3, half as i32);
        a.shr(4, 0, 3);
        a.cmpi(4, 0);
        a.bcc(Cond::Eq, 3);
        a.mov(0, 4);
        a.bcc(Cond::Al, 2);
        a.add(2, 2, 3);
        half /= 2;
    }
    a.cmpi(0, 0);
    a.bcc(Cond::Ne, 2);
    a.addi(2, 2, 1);
    a.mov(0, 2);
    if bits == 128 {
        a.movi(1, 0);
    }
    Ok(())
}

// x & -x isolates the least significant set bit. Subtracting one
// turns the trailing zeros into ones, including the all-zero case.
pub(super) fn ctz(a: &mut Asm64, bits: u32) -> Result<(), String> {
    let width = bits.min(64);
    if bits == 128 {
        a.movi(5, 0);
        a.cmpi(0, 0);
        a.bcc(Cond::Ne, 3);
        a.mov(0, 1);
        a.movi(5, 64);
    }
    a.movi(2, 0);
    a.sub(2, 2, 0);
    a.and(0, 0, 2);
    a.subi(0, 0, 1);
    clz(a, width)?;
    a.movi(2, width as i32);
    a.sub(0, 2, 0);
    if bits == 128 {
        a.add(0, 0, 5);
        a.movi(1, 0);
    }
    Ok(())
}

// Exact integer -> IEEE binary conversion, round to nearest,
// ties to even. R0:R1 starts as low:high and returns the raw bits.
pub(super) fn int_to_float(
    a: &mut Asm64,
    width: u32,
    signed: bool,
    dst: u32,
) -> Result<(), String> {
    let (fraction, bias) = match dst {
        16 => (10, 15),
        128 => (112, 16383),
        32 => (23, 127),
        64 => (52, 1023),
        _ => return Err("unsupported float width".into()),
    };
    if width != 128 {
        extend(a, 0, width, signed);
        if signed {
            a.movi(2, 63);
            a.asr(1, 0, 2);
        } else {
            a.movi(1, 0);
        }
    }
    a.or(2, 0, 1);
    a.cmpi(2, 0);
    let zero = a.here();
    a.bcc(Cond::Eq, 0);
    // Two-word absolute value also covers i128::MIN.
    a.movi(8, 0);
    if signed {
        a.cmpi(1, 0);
        let positive = a.here();
        a.bcc(Cond::Ge, 0);
        a.movi(8, 1);
        a.movi(2, 0);
        a.sub(0, 2, 0);
        a.sub(1, 2, 1);
        a.cmpi(0, 0);
        a.bcc(Cond::Eq, 2);
        a.subi(1, 1, 1);
        super::patch(a, positive, Cond::Ge, a.here())?;
    }
    a.mov(6, 0);
    a.mov(7, 1);
    clz(a, 128)?;
    // Normalize the full magnitude to bit 127, preserving sticky bits.
    a.movi(9, 127 + bias - 1);
    a.sub(9, 9, 0);
    a.mov(2, 0);
    a.mov(0, 6);
    a.mov(1, 7);
    shift128(a, O::Ishl)?;
    if dst == 128 {
        // Keep 113 bits. Adding 0x3fff + the retained LSB before
        // discarding 15 bits rounds ties to even. Shift first so a
        // carry out of the normalized significand reaches the exponent.
        a.mov(6, 0);
        a.movi(2, 15);
        shift128(a, O::Ushr)?;
        a.movi(2, 0x7fff);
        a.and(6, 6, 2);
        a.movi(2, 1);
        a.and(2, 0, 2);
        a.add(6, 6, 2);
        a.cmpi(6, 0x4000);
        let down = a.here();
        a.bcc(Cond::Ule, 0);
        a.addi(0, 0, 1);
        a.cmpi(0, 0);
        a.bcc(Cond::Ne, 2);
        a.addi(1, 1, 1);
        super::patch(a, down, Cond::Ule, a.here())?;
        a.movi(2, 48);
        a.shl(9, 9, 2);
        a.add(1, 1, 9);
    } else {
        a.movi(2, 63 - fraction);
        a.shr(4, 1, 2);
        a.movi(2, fraction + 1);
        a.shl(3, 1, 2);
        a.cmpi(3, 0);
        let down = a.here();
        a.bcc(Cond::Ge, 0); // top discarded bit is clear
        a.movi(2, 1);
        a.shl(3, 3, 2);
        a.or(3, 3, 0);
        a.and(2, 4, 2);
        a.or(3, 3, 2);
        a.cmpi(3, 0);
        a.bcc(Cond::Eq, 2); // exact tie and even
        a.addi(4, 4, 1);
        super::patch(a, down, Cond::Ge, a.here())?;
        // Include the implicit bit by adding to exponent-1. Rounding
        // carry can increment the exponent again (u128::MAX -> f32 infinity).
        a.movi(2, fraction);
        a.shl(9, 9, 2);
        a.add(0, 9, 4);
        if dst == 16 {
            // Saturate a rounded exponent beyond binary16 to infinity.
            a.cmpi(0, 0x7c00);
            a.bcc(Cond::Ule, 2);
            a.movi(0, 0x7c00);
        }
    }
    if signed {
        let lane = u8::from(dst == 128);
        a.movi(2, (dst.min(64) - 1) as i32);
        a.shl(8, 8, 2);
        a.or(lane, lane, 8);
    }
    super::patch(a, zero, Cond::Eq, a.here())
}

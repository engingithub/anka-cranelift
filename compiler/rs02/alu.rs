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
        O::Umulhi if bits < 64 => {
            extend(a, 0, bits, false);
            extend(a, 1, bits, false);
            a.mul(0, 0, 1);
            a.movi(1, bits as i32);
            a.shr(0, 0, 1);
        }
        O::Umulhi => {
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

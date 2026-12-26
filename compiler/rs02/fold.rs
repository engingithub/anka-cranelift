//! Target-independent simplification before Anka validates imports.
//! Never run an ISA legalization pass on the declarations-only CLIF target.
use cranelift_codegen::{
    Context,
    ir::{Function, Inst, InstBuilder, InstructionData as D, Opcode as O, Value, condcodes::IntCC},
    settings,
};
use std::collections::BTreeMap;

fn mask(bits: u32) -> u64 {
    u64::MAX >> (64 - bits)
}
fn signed(x: u64, bits: u32) -> i64 {
    ((x << (64 - bits)) as i64) >> (64 - bits)
}
fn compare(cc: IntCC, x: u64, y: u64, bits: u32) -> u64 {
    use IntCC::*;
    let (a, b) = (signed(x, bits), signed(y, bits));
    u64::from(match cc {
        Equal => x == y,
        NotEqual => x != y,
        SignedLessThan => a < b,
        SignedLessThanOrEqual => a <= b,
        SignedGreaterThan => a > b,
        SignedGreaterThanOrEqual => a >= b,
        UnsignedLessThan => x < y,
        UnsignedLessThanOrEqual => x <= y,
        UnsignedGreaterThan => x > y,
        UnsignedGreaterThanOrEqual => x >= y,
    })
}
fn constant(f: &Function, v: Value) -> Option<(u64, u32)> {
    let d = &f.dfg;
    let v = d.resolve_aliases(v);
    let ty = d.value_type(v);
    if !ty.is_int() || ty.bits() > 64 {
        return None;
    }
    let D::UnaryImm {
        opcode: O::Iconst,
        imm,
    } = d.insts[d.value_def(v).inst()?]
    else {
        return None;
    };
    Some((imm.bits() as u64 & mask(ty.bits()), ty.bits()))
}
fn evaluate(f: &Function, i: Inst) -> Option<u64> {
    let inst = &f.dfg.insts[i];
    let get = |v| constant(f, v);
    let (op, x, y, bits) = match *inst {
        D::IntCompare {
            cond, args: [a, b], ..
        } => {
            let (x, n) = get(a)?;
            return Some(compare(cond, x, get(b)?.0, n));
        }
        D::IntCompareImm { cond, arg, imm, .. } => {
            let (x, n) = get(arg)?;
            return Some(compare(cond, x, imm.bits() as u64 & mask(n), n));
        }
        D::Unary { opcode, arg } => {
            let (x, n) = get(arg)?;
            return match opcode {
                O::Sextend => Some(signed(x, n) as u64),
                O::Uextend | O::Ireduce => Some(x),
                O::Ineg => Some(x.wrapping_neg()),
                O::Bnot => Some(!x),
                _ => None,
            };
        }
        D::Binary {
            opcode,
            args: [a, b],
        } => {
            let (x, n) = get(a)?;
            (opcode, x, get(b)?.0, n)
        }
        D::BinaryImm64 { opcode, arg, imm } => {
            let (x, n) = get(arg)?;
            (opcode, x, imm.bits() as u64, n)
        }
        D::BinaryImm8 { opcode, arg, imm } => {
            let (x, n) = get(arg)?;
            (opcode, x, u64::from(imm), n)
        }
        _ => return None,
    };
    let shift = y as u32 & (bits - 1);
    Some(match op {
        O::Iadd | O::IaddImm => x.wrapping_add(y),
        O::Isub => x.wrapping_sub(y),
        O::Imul | O::ImulImm => x.wrapping_mul(y),
        O::Bor | O::BorImm => x | y,
        O::Band | O::BandImm => x & y,
        O::Bxor | O::BxorImm => x ^ y,
        O::Ishl | O::IshlImm => x << shift,
        O::Ushr | O::UshrImm => x >> shift,
        O::Sshr | O::SshrImm => (signed(x, bits) >> shift) as u64,
        _ => return None,
    })
}
fn removable(op: O) -> bool {
    matches!(
        op,
        O::Iconst
            | O::Icmp
            | O::IcmpImm
            | O::Iadd
            | O::IaddImm
            | O::Isub
            | O::Imul
            | O::ImulImm
            | O::Ineg
            | O::Bnot
            | O::Bor
            | O::BorImm
            | O::Band
            | O::BandImm
            | O::Bxor
            | O::BxorImm
            | O::Ishl
            | O::IshlImm
            | O::Ushr
            | O::UshrImm
            | O::Sshr
            | O::SshrImm
            | O::Uextend
            | O::Sextend
            | O::Ireduce
            | O::SymbolValue
            | O::StackAddr
    )
}
pub(super) fn simplify(f: Function) -> Result<Function, String> {
    let mut ctx = Context::for_function(f);
    let flags = settings::Flags::new(settings::builder());
    loop {
        ctx.flowgraph();
        ctx.eliminate_unreachable_code(&flags)
            .map_err(|e| e.to_string())?;
        ctx.remove_constant_phis(&flags)
            .map_err(|e| e.to_string())?;
        let f = &mut ctx.func;
        let mut changed = false;
        let order: Vec<_> = ctx
            .domtree
            .cfg_postorder()
            .iter()
            .rev()
            .flat_map(|&b| f.layout.block_insts(b))
            .collect();
        for &i in &order {
            if let D::Brif { arg, blocks, .. } = f.dfg.insts[i] {
                if let Some((x, _)) = constant(f, arg) {
                    f.dfg.insts[i] = D::Jump {
                        opcode: O::Jump,
                        destination: blocks[usize::from(x == 0)],
                    };
                    changed = true;
                }
                continue;
            }
            let [v] = f.dfg.inst_results(i) else { continue };
            let ty = f.dfg.value_type(*v);
            if ty.is_int() && ty.bits() <= 64 {
                if let Some(x) = evaluate(f, i) {
                    f.dfg.replace(i).iconst(ty, (x & mask(ty.bits())) as i64);
                }
            }
        }
        if changed {
            continue;
        }
        // Peel dead pure expressions backwards. Loads may be volatile
        // even with notrap. Calls and potentially trapping math stay live.
        let mut uses = BTreeMap::new();
        for &i in &order {
            for v in f.dfg.inst_values(i) {
                *uses.entry(f.dfg.resolve_aliases(v)).or_insert(0usize) += 1;
            }
        }
        for &i in order.iter().rev() {
            if removable(f.dfg.insts[i].opcode())
                && f.dfg
                    .inst_results(i)
                    .iter()
                    .all(|v| uses.get(v).copied().unwrap_or(0) == 0)
            {
                for v in f.dfg.inst_values(i) {
                    *uses.get_mut(&f.dfg.resolve_aliases(v)).unwrap() -= 1;
                }
                f.layout.remove_inst(i);
            }
        }
        ctx.verify(&flags).map_err(|e| e.to_string())?;
        return Ok(ctx.func);
    }
}

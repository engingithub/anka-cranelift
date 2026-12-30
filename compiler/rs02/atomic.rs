//! Rust atomics on the sequentially consistent PAT1 machine.
use super::*;
use anka::anka64::atomic::{Instruction, Op};
use cranelift_codegen::ir::AtomicRmwOp as R;

fn issue(a: &mut Asm64, op: Op, bytes: u8) -> Result<(), String> {
    a.pat(Instruction {
        op,
        bytes,
        address: 0,
        result: (op != Op::Store).then_some(6),
        input: (op != Op::Load).then_some(2),
        extra: (op.cas() || op.scaled()).then_some(4),
        flag: op.cas().then_some(8),
    })
    .map_err(|_| "invalid PAT1 instruction".into())
}

// A private store participates in the same total order without
// depending on a shared lock or on the preceding atomic address.
// Its dedicated byte requires an explicit loader reservation.
pub(super) fn fence(a: &mut Asm64, slot: u32) -> Result<(), String> {
    a.plocal(0, slot);
    a.movi(2, 0);
    issue(a, Op::Store, 1)
}

pub(super) fn lower(
    a: &mut Asm64,
    next: &mut Slots,
    f: &Function,
    i: Inst,
    get: impl Fn(Value) -> Result<Home, &'static str>,
    pointer: Option<(Home, u32)>,
    slot: Option<u32>,
) -> Result<Option<Home>, String> {
    let d = &f.dfg;
    let args = d.inst_args(i);
    let op = match d.insts[i] {
        D::AtomicCas { .. } => Op::Cas,
        D::AtomicRmw { op, .. } => match op {
            R::Add => Op::Add,
            R::Sub => Op::Sub,
            R::And => Op::And,
            R::Or => Op::Or,
            R::Xor => Op::Xor,
            R::Nand => Op::Nand,
            R::Xchg => Op::Exchange,
            R::Smin => Op::SignedMin,
            R::Smax => Op::SignedMax,
            R::Umin => Op::UnsignedMin,
            R::Umax => Op::UnsignedMax,
        },
        _ if d.insts[i].opcode() == O::AtomicLoad => Op::Load,
        _ => Op::Store,
    };
    let store = op == Op::Store;
    let size = d
        .value_type(if store { args[0] } else { d.first_result(i) })
        .bytes();
    if !matches!(size, 1 | 2 | 4 | 8) {
        return Err("unsupported atomic width".into());
    }
    let addr = get(args[usize::from(store)])?;
    let write = op != Op::Load;
    // A 16-byte non-atomic pointee is not a typed atomic slot.
    let pointer = pointer
        .filter(|(receiver, _)| *receiver == addr)
        .map(|(_, n)| n);
    let typed = pointer.is_some();
    let op = if typed {
        if size != 8 {
            return Err("invalid atomic pointer width".into());
        }
        match op {
            Op::Add => Op::Forward,
            Op::Sub => Op::Backward,
            Op::And => Op::AddressAnd,
            Op::Or => Op::AddressOr,
            Op::Xor => Op::AddressXor,
            Op::Load | Op::Store | Op::Exchange | Op::Cas => op,
            _ => return Err("unsupported pointer RMW".into()),
        }
    } else {
        op
    };
    let bytes = if typed { 16 } else { size };
    match addr {
        Home::Thin(_, n, w) if n == bytes && (!write || w) => thin_address(a, addr, 0, bytes)?,
        Home::Mutable(..) | Home::Input(..) | Home::Indexed { .. } | Home::Buffer(..) => {
            field_address(a, addr, bytes, write, 0)?
        }
        Home::Ref(..) | Home::Cell(..) => ref_address(a, addr, 0, 8 * bytes, write)?,
        _ => return Err("invalid protected atomic address".into()),
    }
    let mut operand = |v, r| {
        let h = get(v)?;
        if typed && !op.address() {
            if matches!(d.value_def(d.resolve_aliases(v)).inst().map(|inst|&d.insts[inst]),
                Some(D::UnaryImm {opcode:O::Iconst,imm}) if imm.bits()==0)
            {
                a.movi(r, 0);
                a.movi(r + 1, 0);
                Ok(())
            } else {
                // The operand is the protected value, never the cell address.
                if let Home::Opaque(slot, false) = h {
                    a.plocal(10, slot);
                    a.pload(r, 10, 0);
                    return Ok(());
                }
                thin_address(a, h, r, 0)
            }
        } else {
            load(a, h, r)
        }
    };
    if write {
        operand(
            if store {
                args[0]
            } else {
                *args.last().unwrap()
            },
            2,
        )?;
    }
    if op.cas() {
        operand(args[1], 4)?;
    }
    // CLIF emits strong CAS and an equality test even for weak CAS.
    // A strong implementation is a valid refinement of weak CAS.
    // Rust has already converted element counts to byte offsets.
    if op.scaled() {
        a.movi(4, 1);
    }
    issue(a, op, bytes as u8)?;
    if store {
        return Ok(None);
    }
    Ok(Some(if typed {
        let id = slot.ok_or("missing atomic pointer spill")?;
        a.plocal(10, id);
        a.pstore(6, 10, 0);
        Home::Thin(id, pointer.unwrap(), true)
    } else {
        save(a, next, 6)
    }))
}

// Specialization for the global, word-sized Arc ABI. R10 keeps the
// authenticated allocation across retries. A successful SC decrement
// already supplies acquire ordering for the final release.
pub(super) fn counted_word(a: &mut Asm64, kind: fallible::AllocOp) -> Result<(), String> {
    use fallible::{AllocOp::*, bind, done, jump};
    if matches!(kind, CheckedIncrement) {
        a.cmpi(0, 0);
        let none = jump(a);
        guard_view(a, Cond::Ge);
        a.movi(1, 1);
        a.add(1, 0, 1);
        a.movi(0, 1);
        bind(a, none, Cond::Eq)?;
        done(a);
        return Ok(());
    }
    a.pload(10, 0, 0);
    a.pmov(0, 10);
    let weak = |a: &mut Asm64| {
        a.movi(12, 8);
        a.padd(0, 10, 12);
    };
    if matches!(kind, Downgrade | Upgrade) {
        if matches!(kind, Downgrade) {
            weak(a);
        }
        let mut none = None;
        let retry = a.here();
        issue(a, Op::Load, 8)?;
        if matches!(kind, Downgrade) {
            a.cmpi(6, -1);
            let locked = jump(a);
            patch(a, locked, Cond::Eq, retry)?;
        } else {
            a.cmpi(6, 0);
            let live = jump(a);
            a.movi(0, 0);
            a.movi(1, 0);
            none = Some(jump(a));
            bind(a, live, Cond::Ne)?;
        }
        a.cmpi(6, 0);
        guard_view(a, Cond::Ge);
        a.mov(4, 6);
        a.movi(2, 1);
        a.add(2, 2, 6);
        issue(a, Op::Cas, 8)?;
        a.cmpi(8, 0);
        let failed = jump(a);
        patch(a, failed, Cond::Eq, retry)?;
        a.pmov(0, 10);
        if let Some(site) = none {
            bind(a, site, Cond::Al)?;
        }
        done(a);
        return Ok(());
    }
    let mut finished = vec![];
    if matches!(kind, StrongRelease) {
        a.movi(2, 1);
        issue(a, Op::Sub, 8)?;
        a.cmpi(6, 1);
        finished.push(jump(a));
    }
    weak(a);
    a.movi(2, 1);
    issue(a, Op::Sub, 8)?;
    a.cmpi(6, 1);
    finished.push(jump(a));
    a.pmov(2, 10);
    fallible::release(a);
    for site in finished {
        bind(a, site, Cond::Ne)?;
    }
    done(a);
    Ok(())
}

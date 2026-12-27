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
// cg_clif copies small aggregates via stack_addr and integer accesses.
// Recover stack operations before the stack merge and liveness passes.
// Leave the entire slot alone if any address escapes or aliases a call.
fn local_copies(f: &mut Function, order: &[Inst]) {
    let mut addresses = BTreeMap::new();
    for &i in order {
        // Fixed array initializers address each element with a constant index.
        if let D::Binary {
            opcode: O::Iadd,
            args: [base, index],
        } = f.dfg.insts[i]
            && let Some(&(slot, at)) = addresses.get(&f.dfg.resolve_aliases(base))
            && let Some((delta, _)) = constant(f, index)
            && let Ok(delta) = i32::try_from(delta)
            && let Some(offset) = i32::checked_add(at, delta)
            && offset >= 0
            && offset < f.sized_stack_slots[slot].size as i32
        {
            // Keep the original address calculation intact if the slot escapes.
            addresses.insert(f.dfg.first_result(i), (slot, offset));
        }
        if let D::StackLoad {
            opcode: O::StackAddr,
            stack_slot,
            offset,
        } = f.dfg.insts[i]
        {
            if f.sized_stack_slots[stack_slot].size <= 4080 {
                addresses.insert(f.dfg.first_result(i), (stack_slot, i32::from(offset)));
            }
        }
    }
    if addresses.is_empty() {
        return;
    }
    // Whole-word moves between local aggregates can straddle several
    // fields including an inactive enum payload. Split only single-use
    // copies. Keep the original read and write positions even if CLIF
    // groups several reads before the first write.
    let mut uses = BTreeMap::new();
    for &i in order {
        for v in f.dfg.inst_values(i) {
            *uses.entry(f.dfg.resolve_aliases(v)).or_insert(0usize) += 1;
        }
    }
    let mut moves = BTreeMap::new();
    let mut moved = std::collections::BTreeSet::new();
    for &write in order {
        if let D::Store {
            opcode: O::Store,
            args: [v, dst],
            flags,
            ..
        } = f.dfg.insts[write]
            && flags.notrap()
            && let Some(read) = f.dfg.value_def(f.dfg.resolve_aliases(v)).inst()
            && let D::Load {
                opcode: O::Load,
                arg,
                flags,
                ..
            } = f.dfg.insts[read]
            && flags.notrap()
            && addresses.contains_key(&f.dfg.resolve_aliases(arg))
            && addresses.contains_key(&f.dfg.resolve_aliases(dst))
            && f.dfg.resolve_aliases(v) == f.dfg.first_result(read)
            && uses.get(&f.dfg.first_result(read)) == Some(&1)
            && f.layout.inst_block(read) == f.layout.inst_block(write)
        {
            moves.insert(read, write);
            moved.extend([read, write]);
        }
    }
    let mut escaped = std::collections::BTreeSet::new();
    let mut copies = Vec::new();
    for &i in order {
        for v in f.dfg.inst_values(i) {
            let v = f.dfg.resolve_aliases(v);
            let Some(&(slot, base)) = addresses.get(&v) else {
                continue;
            };
            let (value, offset, store) = match f.dfg.insts[i] {
                D::Binary {
                    opcode: O::Iadd, ..
                } if addresses.contains_key(&f.dfg.first_result(i)) => continue,
                D::Load {
                    opcode: O::Load,
                    flags,
                    offset,
                    ..
                } if flags.notrap() => (f.dfg.first_result(i), offset, false),
                D::Store {
                    opcode: O::Store,
                    flags,
                    offset,
                    args: [val, ptr],
                } if flags.notrap()
                    && f.dfg.resolve_aliases(ptr) == v
                    && f.dfg.resolve_aliases(val) != v =>
                {
                    (val, offset, true)
                }
                _ => {
                    escaped.insert(slot);
                    continue;
                }
            };
            let ty = f.dfg.value_type(value);
            let at = i64::from(base) + i64::from(i32::from(offset));
            // Whole-cell accesses include inlined volatile operations.
            // Keep those in the protected memory path even if local.
            if !ty.is_int()
                || (ty.bytes() >= f.sized_stack_slots[slot].size && !moved.contains(&i))
                || at < 0
                || at + i64::from(ty.bytes()) > i64::from(f.sized_stack_slots[slot].size)
            {
                escaped.insert(slot);
                continue;
            }
            copies.push((i, slot, at as i32, value, store));
        }
    }
    // Compute common boundaries for connected copies to a fixed point.
    // A tagged word is only ever forwarded as one complete home. Any
    // conflict with a narrower access still fails in the stack lowerer.
    let mut cuts: BTreeMap<_, std::collections::BTreeSet<i32>> = BTreeMap::new();
    for &i in order {
        let (s, p, v) = match f.dfg.insts[i] {
            D::StackStore {
                stack_slot,
                offset,
                arg,
                ..
            } => (stack_slot, i32::from(offset), arg),
            D::StackLoad {
                opcode: O::StackLoad,
                stack_slot,
                offset,
            } => (stack_slot, i32::from(offset), f.dfg.first_result(i)),
            _ => continue,
        };
        cuts.entry(s)
            .or_default()
            .extend([p, p + f.dfg.value_type(v).bytes() as i32]);
    }
    let mut local = BTreeMap::new();
    for &(i, s, p, v, _) in &copies {
        if !escaped.contains(&s) {
            let n = f.dfg.value_type(v).bytes() as i32;
            cuts.entry(s).or_default().extend([p, p + n]);
            local.insert(i, (s, p, n));
        }
    }
    let mut edges = vec![];
    for (read, write) in moves {
        if let (Some(&(src, x, n)), Some(&(dst, y, _))) = (local.get(&read), local.get(&write)) {
            edges.push((read, write, src, x, dst, y, n));
        }
    }
    loop {
        let mut changed = false;
        for &(_, _, src, x, dst, y, n) in &edges {
            for (a, b, i, j) in [(src, dst, x, y), (dst, src, y, x)] {
                for k in 1..n {
                    if cuts[&a].contains(&(i + k)) {
                        changed |= cuts.get_mut(&b).unwrap().insert(j + k);
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut split = std::collections::BTreeSet::new();
    for (read, write, src, x, dst, y, n) in edges {
        use cranelift_codegen::cursor::{Cursor, FuncCursor};
        let boundaries: Vec<_> = cuts[&src].range(x..=x + n).copied().collect();
        if boundaries.len() <= 2 {
            continue;
        }
        let mut cursor = FuncCursor::new(f).at_inst(read);
        let mut parts = Vec::new();
        for pair in boundaries.windows(2) {
            let mut pos = pair[0];
            while pos < pair[1] {
                let bytes = 1_i32 << (pair[1] - pos).ilog2();
                let ty = cranelift_codegen::ir::Type::int((bytes * 8) as u16).unwrap();
                parts.push((cursor.ins().stack_load(ty, src, pos), y + pos - x));
                pos += bytes;
            }
        }
        cursor.goto_inst(write);
        for (value, offset) in parts {
            cursor.ins().stack_store(value, dst, offset);
        }
        f.layout.remove_inst(write);
        f.layout.remove_inst(read);
        split.extend([read, write]);
    }
    for (i, slot, at, value, store) in copies {
        if escaped.contains(&slot) || split.contains(&i) {
            continue;
        }
        if store {
            f.dfg.replace(i).stack_store(value, slot, at);
        } else {
            let ty = f.dfg.value_type(value);
            f.dfg.replace(i).stack_load(ty, slot, at);
        }
    }
}
// cg_clif switches to memcpy for longer byte copies. Expand only
// constant, in-bounds copies between distinct small local slots.
fn small_memcpy(f: &mut Function) {
    use cranelift_codegen::{
        cursor::{Cursor, FuncCursor},
        ir::{ExternalName, LibCall, types},
    };
    let mut copies = Vec::new();
    for block in f.layout.blocks() {
        for i in f.layout.block_insts(block) {
            let D::Call { func_ref, .. } = f.dfg.insts[i] else {
                continue;
            };
            if !matches!(
                f.dfg.ext_funcs[func_ref].name,
                ExternalName::LibCall(LibCall::Memcpy)
            ) {
                continue;
            }
            let [dst, src, n] = *f.dfg.inst_args(i) else {
                continue;
            };
            let Some((n @ 1..=8, _)) = constant(f, n) else {
                continue;
            };
            let slot = |v| {
                let inst = f.dfg.value_def(f.dfg.resolve_aliases(v)).inst()?;
                let D::StackLoad {
                    opcode: O::StackAddr,
                    stack_slot,
                    offset,
                } = f.dfg.insts[inst]
                else {
                    return None;
                };
                let size = f.sized_stack_slots[stack_slot].size;
                (i32::from(offset) == 0 && (n as u32..=8).contains(&size)).then_some(stack_slot)
            };
            if let (Some(to), Some(from)) = (slot(dst), slot(src)) {
                if to != from {
                    copies.push((i, to, from, n as i32, dst));
                }
            }
        }
    }
    if copies.is_empty() {
        return;
    }
    // A dead memcpy result must not look like an escaping destination
    // address to local_copies. Keep the pointer when a caller uses it.
    let used: std::collections::BTreeSet<_> = f
        .layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b))
        .flat_map(|i| f.dfg.inst_values(i))
        .map(|v| f.dfg.resolve_aliases(v))
        .collect();
    for (i, to, from, n, dst) in copies {
        let mut cur = FuncCursor::new(f).at_inst(i);
        for at in 0..n {
            let b = cur.ins().stack_load(types::I8, from, at);
            cur.ins().stack_store(b, to, at);
        }
        if cur
            .func
            .dfg
            .inst_results(i)
            .iter()
            .any(|v| used.contains(v))
        {
            cur.func.dfg.replace(i).iadd_imm(dst, 0);
        } else {
            cur.func.layout.remove_inst(i);
        }
    }
}
pub(super) fn simplify(mut f: Function) -> Result<Function, String> {
    small_memcpy(&mut f);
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
        local_copies(f, &order);
        let order: Vec<_> = ctx
            .domtree
            .cfg_postorder()
            .iter()
            .rev()
            .flat_map(|&b| f.layout.block_insts(b))
            .collect();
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

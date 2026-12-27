//! Forward dataflow for symbolic (non-address-taken) stack fields.
//! The lattice records exact byte ranges that may lack a value. A stack
//! copy transports validity. Only an actual use requires a valid value.
use super::*;
use cranelift_codegen::ir::{Inst, StackSlot};
use std::collections::BTreeSet;
type Field = (StackSlot, i64, i64);

fn access(f: &Function, i: Inst) -> Option<(Field, Value, bool)> {
    let d = &f.dfg;
    let (s, off, v, write) = match d.insts[i] {
        D::StackLoad {
            opcode: O::StackLoad,
            stack_slot,
            offset,
        } => (stack_slot, offset, d.first_result(i), false),
        D::StackStore {
            stack_slot,
            offset,
            arg,
            ..
        } => (stack_slot, offset, d.resolve_aliases(arg), true),
        _ => return None,
    };
    Some((
        (
            s,
            i64::from(i32::from(off)),
            i64::from(d.value_type(v).bytes()),
        ),
        v,
        write,
    ))
}

pub(super) struct State {
    // Both words are private locals. The zero in a missing data word is
    // only a placeholder and can never be consumed without a flag check.
    packed: BTreeMap<StackSlot, Home>,
    slots: BTreeMap<Field, (Home, Home)>,
    flags: BTreeMap<Value, Home>,
}
impl State {
    pub(super) fn analyze(
        f: &Function,
        cfg: &ControlFlowGraph,
        order: &[Block],
        excluded: &BTreeSet<StackSlot>,
        casts: &BTreeMap<Value, i64>,
        a: &mut Asm64,
        next: &mut Slots,
    ) -> Self {
        let mut ranges = BTreeSet::new();
        let mut accesses = BTreeMap::new();
        for &b in order {
            let mut ops = vec![];
            for i in f.layout.block_insts(b) {
                if let Some((key, v, write)) =
                    access(f, i).filter(|(key, _, _)| !excluded.contains(&key.0))
                {
                    ranges.insert(key);
                    ops.push((key, v, write));
                }
            }
            accesses.insert(b, ops);
        }
        // The only reads eligible for padding are whole-object ABI casts.
        // Keep one pinned word per such slot so divergent stores update the
        // same backing without confusing fields from different predecessors.
        let mut candidates = BTreeSet::new();
        let mut reject = BTreeSet::new();
        let mut multiple = BTreeSet::new();
        let mut used = BTreeSet::new();
        for &b in order {
            for i in f.layout.block_insts(b) {
                for v in f.dfg.inst_values(i) {
                    let v = f.dfg.resolve_aliases(v);
                    if casts.contains_key(&v) && !used.insert(v) {
                        multiple.insert(v);
                    }
                }
            }
        }
        for ops in accesses.values() {
            for &((slot, at, n), v, write) in ops {
                let size = i64::from(f.sized_stack_slots[slot].size);
                if write {
                    if at < 0 || at + n > size || !matches!(n, 1 | 2 | 4 | 8) {
                        reject.insert(slot);
                    }
                } else if at == 0
                    && (1..=8).contains(&size)
                    && n == (size as u64).next_power_of_two() as i64
                    && casts.get(&v) == Some(&size)
                    && !multiple.contains(&v)
                {
                    candidates.insert(slot);
                } else {
                    reject.insert(slot);
                }
            }
        }
        let mut packed = BTreeMap::new();
        for &slot in candidates.difference(&reject) {
            // Follow every still-unwritten path from entry. Never invent a
            // value where a predecessor left the entire object undefined.
            let mut seen = BTreeSet::new();
            let mut todo = vec![f.layout.entry_block().unwrap()];
            let mut ready = true;
            while let Some(b) = todo.pop() {
                if !seen.insert(b) {
                    continue;
                }
                if let Some(&(_, _, write)) = accesses[&b].iter().find(|op| op.0.0 == slot) {
                    if !write {
                        ready = false;
                        break;
                    }
                } else {
                    todo.extend(cfg.succ_iter(b));
                }
            }
            if ready
                && ranges
                    .iter()
                    .any(|&(s, _, n)| s == slot && n < i64::from(f.sized_stack_slots[s].size))
            {
                a.movi(0, 0);
                packed.insert(slot, save(a, next, 0));
            }
        }
        // Overlapping widths are handled by the existing packed reload path.
        // Never synthesize any portion of a wider load or a tagged cell.
        let mut fields = BTreeSet::new();
        for &(s, p, n) in &ranges {
            if matches!(n, 1 | 2 | 4 | 8)
                && p >= 0
                && p + n <= i64::from(f.sized_stack_slots[s].size)
                && !ranges
                    .range((s, i64::MIN, 0)..=(s, i64::MAX, i64::MAX))
                    .any(|&(_, q, m)| (p, n) != (q, m) && p < q + m && q < p + n)
            {
                fields.insert((s, p, n));
            }
        }
        let mut exits: BTreeMap<Block, BTreeSet<Field>> = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        let mut tracked = BTreeSet::new();
        loop {
            let mut changed = false;
            for &b in order.iter().rev() {
                let mut missing = if Some(b) == f.layout.entry_block() {
                    fields.clone()
                } else {
                    BTreeSet::new()
                };
                for p in cfg.pred_iter(b) {
                    if let Some(prev) = exits.get(&p.block) {
                        missing.extend(prev);
                    }
                }
                for &(key, v, write) in &accesses[&b] {
                    if !fields.contains(&key) {
                        continue;
                    }
                    if write {
                        if invalid.contains(&v) {
                            missing.insert(key);
                        } else {
                            missing.remove(&key);
                        }
                    } else if missing.contains(&key) {
                        changed |= invalid.insert(v);
                        tracked.insert(key);
                    }
                }
                if exits.get(&b) != Some(&missing) {
                    exits.insert(b, missing);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut slots = BTreeMap::new();
        if !tracked.is_empty() {
            a.movi(0, 0);
            for key in tracked {
                slots.insert(key, (save(a, next, 0), save(a, next, 0)));
            }
        }
        Self {
            packed,
            slots,
            flags: BTreeMap::new(),
        }
    }

    pub(super) fn lower(
        &mut self,
        f: &Function,
        i: Inst,
        a: &mut Asm64,
        next: &mut Slots,
        homes: &mut BTreeMap<Value, Home>,
        optional_tails: &BTreeSet<(Inst, usize)>,
        tagged_tails: &BTreeMap<(Inst, usize), u8>,
    ) -> Result<bool, String> {
        if let Some((at, n, v, write, word)) = access(f, i).and_then(|((slot, at, n), v, write)| {
            self.packed.get(&slot).map(|&word| (at, n, v, write, word))
        }) {
            if write {
                let src = *homes.get(&v).ok_or("missing aggregate source")?;
                if !matches!(src, Home::Scalar(_)) {
                    return Err("protected field in numeric aggregate".into());
                }
                if let Some(&flag) = self.flags.get(&v) {
                    load(a, flag, 8)?;
                    a.cmpi(8, 1);
                    guard_view(a, Cond::Eq);
                }
                load(a, src, 0)?;
                if n < 8 {
                    extend(a, 0, (n * 8) as u32, false);
                    let shift = at * 8;
                    if shift != 0 {
                        a.movi(12, shift as i32);
                        a.shl(0, 0, 12);
                    }
                    let mask = !(((1u64 << (n * 8)) - 1) << shift);
                    load(a, word, 1)?;
                    alu::constant(a, 12, mask as i64);
                    a.and(1, 1, 12);
                    a.or(0, 0, 1);
                }
                store(a, word, 0);
            } else {
                load(a, word, 0)?;
                homes.insert(v, save(a, next, 0));
            }
            return Ok(true);
        }
        if self.slots.is_empty() {
            return Ok(false);
        }
        if let Some((v, write, word, valid)) = access(f, i).and_then(|(key, v, write)| {
            self.slots
                .get(&key)
                .map(|&(word, valid)| (v, write, word, valid))
        }) {
            if write {
                let h = *homes.get(&v).ok_or("missing stack source")?;
                if !matches!(h, Home::Scalar(_)) {
                    return Err("protected value in partially initialized field".into());
                }
                load(a, h, 0)?;
                store(a, word, 0);
                if let Some(&flag) = self.flags.get(&v) {
                    load(a, flag, 0)?;
                } else {
                    a.movi(0, 1);
                }
                store(a, valid, 0);
            } else {
                // Snapshot both lanes so later stores cannot change a previous load.
                load(a, word, 0)?;
                homes.insert(v, save(a, next, 0));
                load(a, valid, 0)?;
                self.flags.insert(v, save(a, next, 0));
            }
            return Ok(true);
        }
        for (index, v) in f.dfg.inst_values(i).enumerate() {
            if let Some(&flag) = self.flags.get(&f.dfg.resolve_aliases(v)) {
                // None leaves the second word of Option<Arguments> inactive.
                // Only the exact tail operand may skip its validity check.
                // A scalar first lane must pass the null guard at marshalling,
                // where the tail is discarded without being loaded.
                if optional_tails.contains(&(i, index))
                    && matches!(
                        homes.get(&f.dfg.resolve_aliases(f.dfg.inst_args(i)[index - 1])),
                        Some(Home::Scalar(_))
                    )
                {
                    continue;
                }
                if let Some(&active) = tagged_tails.get(&(i, index)) {
                    let tag = f.dfg.resolve_aliases(f.dfg.inst_args(i)[index - 1]);
                    load(a, *homes.get(&tag).ok_or("missing enum tag")?, 12)?;
                    a.cmpi(12, i32::from(active));
                    let skip = a.here();
                    a.bcc(Cond::Ne, 0);
                    load(a, flag, 8)?;
                    a.cmpi(8, 1);
                    guard_view(a, Cond::Eq);
                    patch(a, skip, Cond::Ne, a.here())?;
                    continue;
                }
                load(a, flag, 8)?;
                a.cmpi(8, 1);
                guard_view(a, Cond::Eq);
            }
        }
        Ok(false)
    }
}

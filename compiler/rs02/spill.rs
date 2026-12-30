//! Compact an oversized frame after edge copies, aliases, and hidden uses
//! (such as bounds checks) have become explicit loads and stores.
use anka::anka64::isa::{Cond, decode};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Block {
    successors: Vec<usize>,
    accesses: Vec<(usize, bool)>,
    live_in: BTreeSet<usize>,
}

/// Local zero, protected pairs, buffers and packets stay in place. Color
/// only scalar locals above that prefix, without changing instruction PCs.
pub(super) fn compact(words: &mut [u32], prefix: usize, scalars: usize) -> Result<usize, String> {
    if scalars <= 1 {
        return Ok(scalars);
    }
    let first = prefix + 1;
    let map = machine(words, first, scalars - 1, false)?;
    Ok(map.into_iter().max().unwrap() + 2)
}

// Reuse only complete, private tagged spills. Pin any address used
// outside an immediate PLOAD/PSTORE, including caller-visible cells.
fn machine(
    words: &mut [u32],
    first: usize,
    count: usize,
    tagged: bool,
) -> Result<Vec<usize>, String> {
    let mut blocks = BTreeMap::from([(0, Block::default())]);
    let mut branches = BTreeMap::new();
    for (pc, &word) in words.iter().enumerate() {
        let ins = decode(word);
        if ins.desc.name == "b" {
            let target = pc
                .checked_add_signed(ins.imm as isize)
                .filter(|&t| t < words.len())
                .ok_or("invalid spill branch")?;
            blocks.entry(target).or_default();
            if pc + 1 < words.len() {
                blocks.entry(pc + 1).or_default();
            }
            branches.insert(pc, (target, ins.cond));
        }
    }
    let starts: Vec<_> = blocks.keys().copied().collect();
    let mut sites = Vec::new();
    let mut pinned = BTreeSet::new();
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(words.len());
        let block = blocks.get_mut(&start).unwrap();
        if let Some(&(target, cond)) = branches.get(&(end - 1)) {
            block.successors.push(target);
            if cond != Cond::Al && end < words.len() {
                block.successors.push(end);
            }
        } else if end < words.len() {
            block.successors.push(end);
        }
        for pc in start..end {
            let ins = decode(words[pc]);
            if ins.desc.name != "plocal" || ins.imm < first as i64 {
                continue;
            }
            let slot = ins.imm as usize - first;
            if slot >= count {
                if tagged {
                    continue;
                }
                return Err("invalid scalar spill index".into());
            }
            sites.push((pc, slot));
            // Ordinary scalar spills always use a private PLOCAL R10
            // followed immediately by a full-word access in this block.
            // Any other use might let a reference outlive the last access.
            if ins.rd == 10 && pc + 1 < end {
                let op = decode(words[pc + 1]);
                if tagged {
                    if op.rs1 == 10
                        && op.rd != 10
                        && op.imm == 0
                        && matches!(op.desc.name, "pload" | "pstore")
                    {
                        block.accesses.push((slot, op.desc.name == "pstore"));
                        continue;
                    }
                } else if op.rs1 == 10
                    && op.raw & 3 == 3
                    && matches!(op.desc.name, "pread" | "pwrite")
                {
                    block.accesses.push((slot, op.desc.name == "pwrite"));
                    continue;
                }
            }
            pinned.insert(slot);
        }
    }
    let colors = color(blocks, pinned, &vec![1; count]);
    for (pc, slot) in sites {
        relocate(&mut words[pc], first + colors[slot]);
    }
    Ok(colors)
}

fn relocate(word: &mut u32, slot: usize) {
    // PLOCAL has an 18-bit immediate. Preserve its destination pair.
    *word = (*word & !0x3ffff) | slot as u32;
}

fn color(
    mut blocks: BTreeMap<usize, Block>,
    mut pinned: BTreeSet<usize>,
    classes: &[usize],
) -> Vec<usize> {
    let starts: Vec<_> = blocks.keys().copied().collect();
    // Backward data flow includes conditional fallthrough and loop edges.
    // Calls retain the caller's frame. Their continuation is fallthrough.
    loop {
        let mut changed = false;
        for &start in starts.iter().rev() {
            let b = &blocks[&start];
            let mut live: BTreeSet<_> = b
                .successors
                .iter()
                .flat_map(|s| blocks[s].live_in.iter().copied())
                .collect();
            for &(slot, write) in b.accesses.iter().rev() {
                if write {
                    live.remove(&slot);
                } else {
                    live.insert(slot);
                }
            }
            if live != b.live_in {
                blocks.get_mut(&start).unwrap().live_in = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Do not let a previous occupant initialize a potentially uninitialized read.
    pinned.extend(&blocks[&0].live_in);
    let mut conflicts = vec![BTreeSet::new(); classes.len()];
    for b in blocks.values() {
        let mut live: BTreeSet<_> = b
            .successors
            .iter()
            .flat_map(|s| blocks[s].live_in.iter().copied())
            .collect();
        for &(slot, write) in b.accesses.iter().rev() {
            if write {
                live.remove(&slot);
                for &other in &live {
                    conflicts[slot].insert(other);
                    conflicts[other].insert(slot);
                }
            } else {
                live.insert(slot);
            }
        }
    }
    let mut color = vec![None; classes.len()];
    for (i, &slot) in pinned.iter().enumerate() {
        color[slot] = Some(i);
    }
    let mut order: Vec<_> = (0..classes.len()).filter(|s| !pinned.contains(s)).collect();
    order.sort_by_key(|&s| std::cmp::Reverse(conflicts[s].len()));
    let mut used = pinned.len();
    let mut sizes = vec![0; classes.len()];
    for slot in order {
        let taken: BTreeSet<_> = conflicts[slot].iter().filter_map(|&s| color[s]).collect();
        let id = (pinned.len()..=used)
            .find(|&n| n == used || (classes[slot] == sizes[n] && !taken.contains(&n)))
            .unwrap();
        sizes[id] = classes[slot];
        color[slot] = Some(id);
        used = used.max(id + 1);
    }
    color.into_iter().map(Option::unwrap).collect()
}

// Only direct, complete sret destinations can start a fresh lifetime.
// Reads extend it through the last use, including calls by value.
// Dynamic offsets, escaping aliases and partial writes
// conservatively keep their storage for the entire function.
pub(super) fn aggregates(
    f: &super::Function,
    cfg: &super::ControlFlowGraph,
    imports: &super::Imports,
    slots: &BTreeMap<cranelift_codegen::ir::StackSlot, usize>,
    count: usize,
    records: &BTreeMap<usize, super::record::Layout>,
) -> Vec<usize> {
    use super::{D, ExternalName, O, Returns, Scalar, has_sret};
    let d = &f.dfg;
    let mut classes = vec![0; count];
    for (&slot, &id) in slots {
        classes[id] = f.sized_stack_slots[slot].size as usize;
    }
    let first = classes.iter().copied().max().unwrap_or(0) + 1;
    for &id in records.keys() {
        classes[id] = first;
    }
    let mut pinned: BTreeSet<_> = (0..count).filter(|&i| classes[i] == 0).collect();
    let mut blocks = BTreeMap::new();
    let ids: BTreeMap<_, _> = f.layout.blocks().enumerate().map(|(i, b)| (b, i)).collect();
    let direct = |v| {
        let i = d.value_def(d.resolve_aliases(v)).inst()?;
        match d.insts[i] {
            D::StackLoad {
                opcode: O::StackAddr,
                stack_slot,
                offset,
            } => Some((*slots.get(&stack_slot)?, i32::from(offset) == 0)),
            _ => None,
        }
    };
    // A constant field projection is still a use of the original
    // object. Follow it up to the load, never across another alias.
    let projected = |i| {
        let base = match d.insts[i] {
            D::BinaryImm64 {
                opcode: O::IaddImm,
                arg,
                ..
            } => arg,
            D::Binary {
                opcode: O::Iadd,
                args: [x, y],
            } => {
                let def = d.value_def(d.resolve_aliases(y)).inst()?;
                if !matches!(
                    d.insts[def],
                    D::UnaryImm {
                        opcode: O::Iconst,
                        ..
                    }
                ) {
                    return None;
                }
                x
            }
            _ => return None,
        };
        Some((direct(base)?.0, false))
    };
    let origin = |v| direct(v).or_else(|| projected(d.value_def(d.resolve_aliases(v)).inst()?));
    for b in f.layout.blocks() {
        let mut block = Block {
            successors: cfg.succ_iter(b).map(|v| ids[&v]).collect(),
            ..Block::default()
        };
        for i in f.layout.block_insts(b) {
            let inst = &d.insts[i];
            if let D::StackLoad {
                opcode: O::StackLoad,
                stack_slot,
                ..
            }
            | D::StackStore { stack_slot, .. } = inst
            {
                if let Some(&id) = slots.get(stack_slot) {
                    if records.contains_key(&id)
                        && matches!(
                            inst,
                            D::StackLoad {
                                opcode: O::StackLoad,
                                ..
                            }
                        )
                    {
                        block.accesses.push((id, false));
                    } else {
                        pinned.insert(id);
                    }
                }
            }
            // Block arguments are stored separately from inst_args.
            for target in inst.branch_destination(&d.jump_tables, &d.exception_tables) {
                for arg in target.args(&d.value_lists).filter_map(|v| v.as_value()) {
                    if let Some((id, _)) = origin(arg) {
                        pinned.insert(id);
                    }
                }
            }
            for (j, &v) in d.inst_args(i).iter().enumerate() {
                let Some((id, whole)) = origin(v) else {
                    continue;
                };
                if projected(i).is_some() {
                    continue;
                }
                if let D::Store {
                    args: [_, ptr],
                    offset,
                    ..
                } = *inst
                {
                    if j == 1 && whole && i32::from(offset) == 0 && records.contains_key(&id) {
                        let mut at = 0;
                        let mut op = Some(i);
                        while let Some(k) = op {
                            let D::Store {
                                args: [v, p],
                                offset,
                                ..
                            } = d.insts[k]
                            else {
                                break;
                            };
                            if p != ptr || i32::from(offset) != at || d.value_type(v).bits() != 64 {
                                break;
                            }
                            at += 8;
                            op = f.layout.next_inst(k);
                        }
                        if at as u32 == records[&id].size {
                            block.accesses.push((id, true));
                            continue;
                        }
                    }
                    if j == 1 && records.contains_key(&id) {
                        block.accesses.push((id, false));
                        continue;
                    }
                }
                if matches!(inst, D::Load { .. }) {
                    block.accesses.push((id, false));
                    continue;
                }
                if let D::Call { func_ref, .. } = inst {
                    let ext = &d.ext_funcs[*func_ref];
                    if let ExternalName::LibCall(cranelift_codegen::ir::LibCall::Memcpy) = ext.name
                    {
                        if let [_, _, len] = d.inst_args(i) {
                            if j == 1 {
                                block.accesses.push((id, false));
                                continue;
                            }
                            if j == 0
                                && whole
                                && records
                                    .get(&id)
                                    .is_some_and(|l| super::record::count(f, *len) == Ok(l.size))
                            {
                                block.accesses.push((id, true));
                                continue;
                            }
                        }
                    }
                    if let ExternalName::User(key) = ext.name {
                        if let Some((_, params, result, _)) =
                            imports.get(&f.params.user_named_funcs()[key].index)
                        {
                            let sret = has_sret(&d.signatures[ext.signature]);
                            if j == 0
                                && sret
                                && whole
                                && match records.get(&id) {
                                    Some(layout) => {
                                        super::record::Layout::from(result).as_ref() == Some(layout)
                                    }
                                    None => {
                                        matches!(result,Returns::Aggregate(n) if *n as usize==classes[id])
                                    }
                                }
                            {
                                // Record the destination first. Backward traversal
                                // then makes even dying call inputs interfere.
                                block.accesses.push((id, true));
                                continue;
                            }
                            let owned =
                                Scalar::clif_inputs(params, usize::from(sret)).any(|(k, p)| {
                                    k == j
                                        && (matches!(p, Some(Scalar::Owned(_)))
                                            || (records.contains_key(&id)
                                                && matches!(p, Some(Scalar::OwnedRecord(_)))))
                                });
                            if owned {
                                block.accesses.push((id, false));
                                continue;
                            }
                        }
                    }
                }
                pinned.insert(id);
            }
        }
        blocks.insert(ids[&b], block);
    }
    color(blocks, pinned, &classes)
}

// Rewrite all local indices together, including TC144 packet metadata.
// Scalar coloring already ran. Its slots shift as a contiguous suffix.
pub(super) fn protected(
    words: &mut [u32],
    pointers: usize,
    storage: &mut Vec<usize>,
    map: &[usize],
    packets: &mut BTreeMap<u64, u32>,
) -> Result<usize, String> {
    let tags = machine(words, 1, pointers, true)?;
    let used = 1 + tags.into_iter().max().unwrap();
    let mut sizes = vec![0; map.iter().max().map_or(0, |n| n + 1)];
    for (&id, &n) in map.iter().zip(storage.iter()) {
        sizes[id] = sizes[id].max(n);
    }
    let shift = |old: usize| {
        let index = old - pointers - 1;
        used + 1
            + if index < map.len() {
                map[index]
            } else {
                sizes.len() + (index - map.len())
            }
    };
    for w in words {
        let ins = decode(*w);
        if ins.desc.name == "plocal" && ins.imm > pointers as i64 {
            relocate(w, shift(ins.imm as usize));
        }
    }
    for slot in packets.values_mut() {
        *slot = shift(*slot as usize) as u32;
    }
    *storage = sizes;
    Ok(used)
}

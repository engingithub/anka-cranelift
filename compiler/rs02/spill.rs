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
            if slot >= scalars - 1 {
                return Err("invalid scalar spill index".into());
            }
            sites.push((pc, slot));
            // Ordinary scalar spills always use a private PLOCAL R10
            // followed immediately by a full-word access in this block.
            // Any other use might let a reference outlive the last access.
            if ins.rd == 10 && pc + 1 < end {
                let op = decode(words[pc + 1]);
                if op.rs1 == 10 && op.raw & 3 == 3 && matches!(op.desc.name, "pread" | "pwrite") {
                    block.accesses.push((slot, op.desc.name == "pwrite"));
                    continue;
                }
            }
            pinned.insert(slot);
        }
    }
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
    let mut conflicts = vec![BTreeSet::new(); scalars - 1];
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
    let mut color = vec![None; scalars - 1];
    for (i, &slot) in pinned.iter().enumerate() {
        color[slot] = Some(i);
    }
    let mut order: Vec<_> = (0..scalars - 1).filter(|s| !pinned.contains(s)).collect();
    order.sort_by_key(|&s| std::cmp::Reverse(conflicts[s].len()));
    let mut used = pinned.len();
    for slot in order {
        let taken: BTreeSet<_> = conflicts[slot].iter().filter_map(|&s| color[s]).collect();
        let id = (pinned.len()..=used).find(|n| !taken.contains(n)).unwrap();
        color[slot] = Some(id);
        used = used.max(id + 1);
    }
    for (pc, slot) in sites {
        // PLOCAL has an 18-bit immediate. Preserve its destination pair.
        words[pc] = (words[pc] & !0x3ffff) | (first + color[slot].unwrap()) as u32;
    }
    Ok(used + 1)
}

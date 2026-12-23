//! Replay opaque identities, without assuming which pair B and C received.
//! One straight-line SSA block, stable authority and up to three private spill cells.
use super::*;
use regalloc2::{OperandConstraint, OperandPos, ProgPoint};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Location {
    R6,
    R8,
    Spill(usize),
}

impl Location {
    fn decode(a: Allocation) -> Result<Self, String> {
        if a.as_reg() == Some(LOW) {
            return Ok(Self::R6);
        }
        if a.as_reg() == Some(HIGH) {
            return Ok(Self::R8);
        }
        // A pointer occupies two aligned 8-byte logical slots.
        match a.as_stack().map(|s| s.index()) {
            Some(n @ (0 | 2 | 4)) => Ok(Self::Spill(n / 2)),
            _ => Err(format!("unsupported pointer location {a:?}")),
        }
    }

    fn is_cell(self) -> bool {
        matches!(self, Self::Spill(_))
    }

    fn index(self) -> usize {
        match self {
            Self::R6 => 0,
            Self::R8 => 1,
            Self::Spill(n) => 2 + n,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::R6 => "R6:R7",
            Self::R8 => "R8:R9",
            Self::Spill(n) => ["spill 0", "spill 2", "spill 4"][n],
        }
    }
}

#[derive(Debug)]
pub(super) enum Step {
    Original(Inst),
    RedundantReload,
    RedundantPairMove,
    Move { src: Location, dst: Location },
}

// A value remains recoverable until its last use. Each location holds a
// complete tagged pair. Reads and protected copies leave the source intact.
struct LiveCopies {
    cells: [Option<usize>; 5],
    remaining: Vec<usize>,
}

impl LiveCopies {
    fn new(f: &impl Function) -> Result<Self, String> {
        let mut remaining = vec![0; f.num_vregs()];
        let mut defined = vec![false; f.num_vregs()];
        for inst in f.block_insns(f.entry_block()).iter() {
            if f.is_branch(inst)
                || f.is_ret(inst) != (inst.index() + 1 == f.num_insts())
                || f.inst_clobbers(inst) != PRegSet::empty()
            {
                return Err(format!("unsupported control flow or clobbers at {inst:?}"));
            }
            for op in f.inst_operands(inst) {
                if !matches!(
                    (op.kind(), op.pos()),
                    (OperandKind::Def, OperandPos::Late) | (OperandKind::Use, OperandPos::Early)
                ) {
                    return Err(format!("unsupported operand timing at {inst:?}"));
                }
                let id = op.vreg().vreg();
                if op.vreg().class() != PTR || id >= remaining.len() {
                    return Err(format!("invalid pointer at {inst:?}"));
                }
                match op.kind() {
                    OperandKind::Def if !defined[id] => defined[id] = true,
                    OperandKind::Use if defined[id] => remaining[id] += 1,
                    _ => return Err(format!("invalid SSA value v{id} at {inst:?}")),
                }
            }
        }
        Ok(Self {
            cells: [None; 5],
            remaining,
        })
    }

    fn write(&mut self, dst: Location, id: usize) -> Result<(), String> {
        if let Some(old) = self.cells[dst.index()] {
            if old == id {
                return Err(format!("redundant copy of v{id} into {}", dst.name()));
            }
            if self.remaining[old] > 0
                && self.cells.iter().filter(|&&v| v == Some(old)).count() == 1
            {
                return Err(format!(
                    "lost value v{old}: last live copy in {}",
                    dst.name()
                ));
            }
        }
        self.cells[dst.index()] = Some(id);
        Ok(())
    }

    fn copy(&mut self, src: Location, dst: Location) -> Result<Step, String> {
        let id = self.cells[src.index()].ok_or_else(|| format!("uninitialized {}", src.name()))?;
        if self.remaining[id] == 0 {
            return Err(format!("copy of dead value v{id}"));
        }
        // Ion may reload a spilled SSA value whose register copy survived.
        if src.is_cell() && !dst.is_cell() && self.cells[dst.index()] == Some(id) {
            return Ok(Step::RedundantReload);
        }
        // A reload can leave the same live value in both pairs across a read.
        if src != dst && !src.is_cell() && !dst.is_cell() && self.cells[dst.index()] == Some(id) {
            return Ok(Step::RedundantPairMove);
        }
        self.write(dst, id)?;
        Ok(Step::Move { src, dst })
    }
}

// The backend must separately admit opcodes and establish stable authority.
// Function exposes register effects, not calls, traps or descriptor lifetimes.
pub(super) fn replay(f: &impl Function, out: &Output) -> Result<Vec<Step>, String> {
    if f.num_blocks() != 1 || f.num_insts() == 0 || f.entry_block() != Block::new(0) {
        return Err("expected one nonempty entry block".into());
    }
    let block = f.entry_block();
    let range = f.block_insns(block);
    if range.len() != f.num_insts()
        || range.first() != Inst::new(0)
        || !f.block_params(block).is_empty()
        || !f.block_succs(block).is_empty()
        || !f.block_preds(block).is_empty()
        || f.multi_spillslot_named_by_last_slot()
    {
        return Err("unsupported block or spill convention".into());
    }
    if !matches!(out.num_spillslots, 2 | 4 | 6) || f.spillslot_size(PTR) != 2 {
        return Err("expected one to three 16-byte pointer cells".into());
    }
    // The regalloc2 iterator assumes sorted edits and omits trailing edits.
    if !out.edits.is_sorted_by_key(|e| e.0)
        || out
            .edits
            .last()
            .is_some_and(|e| e.0 > ProgPoint::before(Inst::new(f.num_insts() - 1)))
    {
        return Err("unordered or trailing edit".into());
    }
    if out.inst_alloc_offsets.len() != f.num_insts()
        || out.inst_alloc_offsets.first() != Some(&0)
        || !out.inst_alloc_offsets.is_sorted()
        || out
            .inst_alloc_offsets
            .last()
            .is_some_and(|&n| n as usize > out.allocs.len())
    {
        return Err("invalid operand offsets".into());
    }
    let mut state = LiveCopies::new(f)?;
    let mut trace = vec![];
    let mut used_cells = 0;
    // With two pairs, the source determines the direction of a PMOV.
    let mut moved_from = [false; 2];
    for item in out.block_insts_and_edits(f, f.entry_block()) {
        match item {
            InstOrEdit::Inst(i) => {
                let allocs = out.inst_allocs(i);
                if allocs.len() != f.inst_operands(i).len() {
                    return Err(format!("operand count at {i:?}"));
                }
                for (op, &a) in f.inst_operands(i).iter().zip(allocs) {
                    let loc = Location::decode(a)?;
                    let allowed = match op.constraint() {
                        OperandConstraint::Reg | OperandConstraint::Any => !loc.is_cell(),
                        OperandConstraint::FixedReg(r) => a.as_reg() == Some(r),
                        _ => false,
                    };
                    if !allowed {
                        return Err(format!("operand constraint at {i:?}"));
                    }
                    let id = op.vreg().vreg();
                    match op.kind() {
                        OperandKind::Def => state.write(loc, id)?,
                        OperandKind::Use => {
                            if state.cells[loc.index()] != Some(id) {
                                return Err(format!("expected v{id} at {i:?} in {}", loc.name()));
                            }
                            state.remaining[id] -= 1;
                        }
                    }
                }
                moved_from.fill(false);
                trace.push(Step::Original(i));
            }
            InstOrEdit::Edit(Edit::Move { from, to }) => {
                let src = Location::decode(*from)?;
                let dst = Location::decode(*to)?;
                if src.is_cell() && dst.is_cell() {
                    return Err("stack-to-stack move".into());
                }
                for loc in [src, dst] {
                    if let Location::Spill(n) = loc {
                        used_cells |= 1 << n;
                    }
                }
                if !src.is_cell() && !dst.is_cell() {
                    if moved_from[src.index()] {
                        return Err("duplicate pair move between instructions".into());
                    }
                    moved_from[src.index()] = true;
                }
                trace.push(state.copy(src, dst)?);
            }
        }
    }
    if used_cells != (1 << (out.num_spillslots / 2)) - 1 {
        return Err("spill edits disagree with allocator slot count".into());
    }
    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use regalloc2::SpillSlot;

    #[test]
    fn rejects_empty_regions_and_unmodeled_operand_timing() {
        let (mut f, out) = allocate(Pressure::new()).unwrap();
        f.0[1].1[0] = Operand::reg_fixed_use_at_end(VReg::new(0, PTR), HIGH);
        assert!(replay(&f, &out).unwrap_err().contains("operand timing"));
        f.0.clear();
        assert!(replay(&f, &out).unwrap_err().contains("nonempty"));
    }

    #[test]
    fn real_pressure_preserves_a_and_c() {
        let (f, out) = allocate(Pressure::new()).unwrap();
        replay(&f, &out).unwrap();
    }

    #[test]
    fn accepts_either_pair_for_b() {
        for pair in [LOW, HIGH] {
            let mut f = Pressure::new();
            f.0[2].1[0] = Operand::reg_fixed_def(VReg::new(1, PTR), pair);
            f.0[4].1[0] = Operand::reg_fixed_use(VReg::new(1, PTR), pair);
            let (f, out) = allocate(f).unwrap();
            replay(&f, &out).unwrap();
        }
    }

    #[test]
    fn accepts_real_four_edit_schedule() {
        let (f, out) = allocate(Pressure::moving_b()).unwrap();
        assert_eq!(out.edits.len(), 4);
        replay(&f, &out).unwrap();
    }

    #[test]
    fn b_cannot_displace_the_only_copy_of_a() {
        let (f, mut out) = allocate(Pressure::moving_b()).unwrap();
        out.edits.remove(1);
        assert!(replay(&f, &out).unwrap_err().contains("last live copy"));
    }

    #[test]
    fn rejects_missing_reversed_or_duplicate_b_moves() {
        for mutation in 0..3 {
            let (f, mut out) = allocate(Pressure::moving_b()).unwrap();
            match mutation {
                0 => {
                    out.edits.remove(2);
                }
                1 => {
                    let Edit::Move { from, to } = &mut out.edits[2].1;
                    std::mem::swap(from, to);
                }
                _ => out.edits.insert(2, out.edits[2].clone()),
            }
            assert!(replay(&f, &out).is_err());
        }
    }

    #[test]
    fn real_cycle_requires_two_disjoint_cells() {
        let (f, mut out) = allocate(Pressure::swap()).unwrap();
        assert_eq!(out.num_spillslots, 4);
        replay(&f, &out).unwrap();
        out.num_spillslots = 2;
        assert!(replay(&f, &out).unwrap_err().contains("slot count"));
        out.num_spillslots = 4;
        let Edit::Move { to, .. } = &mut out.edits[2].1;
        *to = Allocation::stack(SpillSlot::new(0));
        assert!(replay(&f, &out).unwrap_err().contains("lost value v0"));
    }

    #[test]
    fn rejects_uninitialized_temp_and_direct_cell_copy() {
        let (f, mut out) = allocate(Pressure::swap()).unwrap();
        let Edit::Move { from, .. } = &mut out.edits[2].1;
        *from = Allocation::stack(SpillSlot::new(0));
        assert!(replay(&f, &out).unwrap_err().contains("stack-to-stack"));
        out.edits.remove(2);
        // Try the temporary reload before the register move.
        out.edits.swap(2, 3);
        assert!(replay(&f, &out).unwrap_err().contains("uninitialized"));
    }

    #[test]
    fn moving_c_before_b_dies_destroys_its_last_copy() {
        let (f, mut out) = allocate(Pressure::moving_c()).unwrap();
        out.edits[2].0 = ProgPoint::before(Inst::new(4));
        assert!(replay(&f, &out).unwrap_err().contains("lost value v1"));
    }

    #[test]
    fn rejects_dead_sources_and_overwriting_the_only_spilled_copy() {
        for (source, reason) in [(0, "dead value v1"), (1, "lost value v0")] {
            let (f, mut out) = allocate(Pressure::new()).unwrap();
            let from = out.inst_allocs(Inst::new(4))[source];
            let to = Allocation::stack(SpillSlot::new(0));
            out.edits.insert(
                2,
                (ProgPoint::before(Inst::new(5)), Edit::Move { from, to }),
            );
            assert!(replay(&f, &out).unwrap_err().contains(reason));
        }
    }

    #[test]
    fn rejects_uninitialized_sources_and_unvisited_edits() {
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        out.edits[0].0 = ProgPoint::before(Inst::new(0));
        assert!(replay(&f, &out).unwrap_err().contains("uninitialized"));
        out.edits.last_mut().unwrap().0 = ProgPoint::after(Inst::new(5));
        assert!(replay(&f, &out).unwrap_err().contains("trailing"));
        out.edits.last_mut().unwrap().0 = ProgPoint::before(Inst::new(5));
        out.edits.swap(0, 1);
        assert!(replay(&f, &out).unwrap_err().contains("unordered"));
    }

    #[test]
    fn checks_fixed_register_even_if_both_pairs_hold_a() {
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        out.allocs[1] = Allocation::reg(LOW);
        assert!(replay(&f, &out).unwrap_err().contains("constraint"));
    }

    #[test]
    fn rejects_wrong_use_even_when_both_values_are_recoverable() {
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        let start = out.inst_alloc_offsets[4] as usize;
        out.allocs.swap(start, start + 1);
        assert!(replay(&f, &out).unwrap_err().contains("expected v1"));
    }

    #[test]
    fn excludes_scalars_split_pairs_and_reserved_registers() {
        let env = machine();
        let preferred = env
            .preferred_regs_by_class
            .map(|regs| regs.into_iter().collect::<Vec<_>>());
        for r in 0..16 {
            let scalar = PReg::new(r, RegClass::Int);
            let pair = PReg::new(r, PTR);
            assert_eq!(preferred[0].contains(&scalar), r < 6);
            assert_eq!(preferred[PTR as usize].contains(&pair), matches!(r, 6 | 8));
            assert!(Location::decode(Allocation::reg(scalar)).is_err());
            assert_eq!(
                Location::decode(Allocation::reg(pair)).is_ok(),
                matches!(r, 6 | 8)
            );
        }
        assert_eq!(env.scratch_by_class, [None; 3]);
    }

    #[test]
    fn rejects_misaligned_and_extra_spills() {
        for index in [1, 3, 5, 6] {
            assert!(Location::decode(Allocation::stack(SpillSlot::new(index))).is_err());
        }
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        out.num_spillslots += 2;
        assert!(replay(&f, &out).is_err());
    }

    #[test]
    fn rejects_reload_over_live_c() {
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        let c = out.inst_allocs(Inst::new(4))[1];
        let Edit::Move { to, .. } = &mut out.edits.last_mut().unwrap().1;
        *to = c;
        assert!(replay(&f, &out).unwrap_err().contains("lost value"));
    }

    #[test]
    fn rejects_missing_spill() {
        let (f, mut out) = allocate(Pressure::new()).unwrap();
        out.edits.remove(1);
        assert!(replay(&f, &out).is_err());
    }
}

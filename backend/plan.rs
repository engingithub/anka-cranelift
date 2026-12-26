//! Checked lowering of allocator edits only. Original instructions are
//! synthetic markers. The frame inputs are supplied by the fixture.
use super::{audit, Function, Inst, Output};
use audit::Location;
use std::fmt;

pub(super) const MANIFEST_VERSION: u64 = 7;
pub(super) const SLOT: u32 = 1;
pub(super) const SCRATCH: u8 = 10;
const SCRATCH_MASK: u16 = 0b11 << SCRATCH;

#[derive(Clone, Copy)]
struct Local {
    offset: u64,
    length: u64,
    alignment: u64,
    flags: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    context: u64,
    domain: u64,
    activation: u64,
    generation: u64,
}

#[derive(Clone, Copy)]
struct Site {
    current: Owner,
    live: bool,
    // Physical lanes occupied by other values at this edit boundary.
    busy: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Shared,
    Independent,
}

impl Layout {
    fn base_count(self) -> usize {
        match self {
            Self::Shared => 2,
            Self::Independent => 4,
        }
    }
}

pub(super) struct Frame {
    pub(super) layout: Layout,
    call_scalars: usize,
    call_pointers: usize,
    storage_sizes: Vec<usize>,
    cells: usize,
    base: u64,
    size: u64,
    locals: Vec<Local>,
    owner: Owner,
    store: Site,
    reload: Site,
}

impl Frame {
    pub(super) fn fixture() -> Self {
        let owner = Owner {
            context: 2,
            domain: 4,
            activation: 7,
            generation: 9,
        };
        let site = Site {
            current: owner,
            live: true,
            busy: 0,
        };
        Self {
            layout: Layout::Shared,
            call_scalars: 0,
            call_pointers: 0,
            storage_sizes: vec![],
            cells: 1,
            base: 32768,
            size: 32,
            owner,
            store: site,
            reload: site,
            locals: vec![
                Local {
                    offset: 0,
                    length: 16,
                    alignment: 16,
                    flags: 1,
                },
                Local {
                    offset: 16,
                    length: 16,
                    alignment: 16,
                    flags: 3,
                },
            ],
        }
    }

    // Keep local 1 reserved for tagged spills. Every additional SSA
    // scalar crossing a call owns a separate checked scalar local.
    #[allow(dead_code)]
    pub(super) fn call(scalars: usize, pointers: usize, buffers: usize) -> Result<Self, String> {
        if buffers > 127 {
            return Err("call frame exceeds local limit".into());
        }
        Self::with_storage(scalars, pointers, &vec![32; buffers])
    }

    // Each by-value argument, indirect result and TC144 packet has
    // a separate bounded local. Sizes are rounded to frame units.
    pub(super) fn with_storage(
        scalars: usize,
        pointers: usize,
        storage: &[usize],
    ) -> Result<Self, String> {
        if storage.iter().any(|&n| n == 0 || n > 4080 || n % 16 != 0) {
            return Err("invalid call storage size".into());
        }
        let units = storage.iter().sum::<usize>() / 16;
        if !(1..=254).contains(&pointers) || scalars.max(1) + units > 255 - pointers {
            return Err("call frame exceeds local limit".into());
        }
        let mut frame = Self::fixture();
        frame.call_pointers = pointers - 1;
        for _ in 0..frame.call_pointers {
            frame.locals.push(Local {
                offset: frame.size,
                ..frame.locals[1]
            });
            frame.size += 16;
        }
        frame.storage_sizes = storage.to_vec();
        for &length in storage {
            frame.locals.push(Local {
                offset: frame.size,
                length: length as u64,
                ..frame.locals[0]
            });
            frame.size += length as u64;
        }
        frame.call_scalars = scalars.saturating_sub(1);
        for _ in 0..frame.call_scalars {
            frame.locals.push(Local {
                offset: frame.size,
                ..frame.locals[0]
            });
            frame.size += 16;
        }
        frame.check_layout()?;
        Ok(frame)
    }

    pub(super) fn independent() -> Self {
        let mut frame = Self::fixture();
        frame.layout = Layout::Independent;
        frame.size = 64;
        // Keep spill local 1 fixed so C02.3 emits identical bytes.
        let data = frame.locals[0];
        frame
            .locals
            .extend([Local { offset: 32, ..data }, Local { offset: 48, ..data }]);
        frame
    }

    pub(super) fn for_output(layout: Layout, out: &Output) -> Result<Self, String> {
        let mut frame = match layout {
            Layout::Shared => Self::fixture(),
            Layout::Independent => Self::independent(),
        };
        if !matches!(out.num_spillslots, 2 | 4 | 6) {
            return Err("unsupported spill count".into());
        }
        frame.cells = out.num_spillslots / 2;
        for _ in 1..frame.cells {
            frame.locals.push(Local {
                offset: frame.size,
                ..frame.locals[SLOT as usize]
            });
            frame.size += 16;
        }
        frame.check_layout()?;
        Ok(frame)
    }

    pub(super) fn spill_indices(&self) -> impl Iterator<Item = u32> {
        let start = self.layout.base_count() as u32;
        std::iter::once(SLOT).chain(start..start + self.cells as u32 - 1)
    }

    pub(super) fn size_bytes(&self) -> u64 {
        self.size
    }

    pub(super) fn stack_top(&self) -> u64 {
        // Called after metadata validates the frame span.
        self.base + self.size
    }

    // TC144 v7, one entry frame. Literal, static and call tables are empty.
    pub(super) fn metadata(&self, code_len: u64) -> Result<Vec<u8>, String> {
        self.frame_metadata(&[code_len])
    }

    // Each function uses the same checked local layout. Ends are exclusive.
    pub(super) fn frame_metadata(&self, ends: &[u64]) -> Result<Vec<u8>, String> {
        let mut bytes = self.module_metadata(ends)?;
        // Direct boot needs the merged empty call table that ankald adds.
        bytes.extend([144u64, 1, 32, 0].into_iter().flat_map(u64::to_le_bytes));
        Ok(bytes)
    }

    pub(super) fn module_metadata(&self, ends: &[u64]) -> Result<Vec<u8>, String> {
        self.check_layout()?;
        let code_len = *ends.last().ok_or("missing entry frame")?;
        let mut words = vec![1345400887, MANIFEST_VERSION, code_len, ends.len() as u64];
        let mut entry = 0;
        for &end in ends {
            if end <= entry || !end.is_multiple_of(4) {
                return Err("invalid function span".into());
            }
            words.extend([entry, end, self.size, self.locals.len() as u64]);
            for local in &self.locals {
                words.extend([local.offset, local.length, local.alignment, local.flags]);
            }
            entry = end;
        }
        words.extend([0, 0, 0]);
        Ok(words.into_iter().flat_map(u64::to_le_bytes).collect())
    }

    // Call frames append scalar locals after the reserved spill.
    fn check_layout(&self) -> Result<(), String> {
        if !(1..=3).contains(&self.cells) {
            return Err("invalid cell count".into());
        }
        let count = self.layout.base_count() + self.cells - 1
            + self.call_scalars
            + self.call_pointers
            + self.storage_sizes.len();
        let storage_extra =
            self.storage_sizes.iter().sum::<usize>() / 16 - self.storage_sizes.len();
        if !self.base.is_multiple_of(16)
            || self.size != (count + storage_extra) as u64 * 16
            || self.base.checked_add(self.size).is_none()
            || self.locals.len() != count
        {
            return Err("invalid frame span or local count".into());
        }
        let start = 2 + self.call_pointers;
        let mut offset = 0;
        for (index, local) in self.locals.iter().enumerate() {
            let len = index
                .checked_sub(start)
                .and_then(|i| self.storage_sizes.get(i))
                .copied()
                .unwrap_or(16) as u64;
            let flags = if self.spill_indices().any(|i| i as usize == index)
                || (2..2 + self.call_pointers).contains(&index)
            {
                3
            } else {
                1
            };
            if (local.offset, local.length, local.alignment, local.flags)
                != (offset, len, 16, flags)
            {
                return Err(format!("invalid declaration for local {index}"));
            }
            offset += len;
        }
        Ok(())
    }

    // Used by the isolated scalar caller and its standalone negative tests.
    #[allow(dead_code)]
    pub(super) fn scalar_slot(&self, slot: usize) -> Result<u32, String> {
        self.check_layout()?;
        self.check_site(self.store, "PWRITE")?;
        self.check_site(self.reload, "PREAD")?;
        // The scalar-only caller owns local zero. Pointer cells cannot hold integers.
        let local = &self.locals[0];
        if slot != 0 || local.flags != 1 || local.length < 8 || local.alignment < 8 {
            return Err("invalid scalar spill slot".into());
        }
        Ok(0)
    }

    fn check_site(&self, site: Site, op: &str) -> Result<(), String> {
        if !site.live || site.current != self.owner {
            return Err(format!("{op}: expired or mismatched frame binding"));
        }
        if site.busy & SCRATCH_MASK != 0 {
            return Err(format!("{op}: R10:R11 unavailable"));
        }
        Ok(())
    }
}

// Register operands name the low lane, following Asm64. The private
// constructor excludes all pairs other than C01's two resident locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pair(u8);

impl Pair {
    pub(super) fn start(self) -> u8 {
        self.0
    }
}

impl TryFrom<Location> for Pair {
    type Error = String;
    fn try_from(l: Location) -> Result<Self, String> {
        match l {
            Location::R6 => Ok(Self(6)),
            Location::R8 => Ok(Self(8)),
            Location::Spill(_) => Err("expected a resident pointer pair".into()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Instruction {
    Pmov { dst: Pair, src: Pair },
    Plocal { dst: u8, index: u32 },
    Pstore { src: Pair, address: u8, disp: i32 },
    Pload { dst: Pair, address: u8, disp: i32 },
}

impl fmt::Display for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Instruction::*;
        match self {
            Pmov { dst, src } => write!(f, "PMOV R{}, R{}", dst.0, src.0),
            Plocal { dst, index } => write!(f, "PLOCAL R{dst}, {index}"),
            Pstore { src, address, disp } => write!(f, "PSTORE R{}, R{address}, {disp}", src.0),
            Pload { dst, address, disp } => write!(f, "PLOAD R{}, R{address}, {disp}", dst.0),
        }
    }
}

#[derive(Debug)]
pub(super) enum Step {
    Original(Inst),
    Protected(Instruction),
}

pub(super) fn lower(f: &impl Function, out: &Output, frame: &Frame) -> Result<Vec<Step>, String> {
    use Instruction::*;
    use Location::Spill;
    use Step::Protected;
    let trace = audit::replay(f, out)?;
    frame.check_layout()?;
    if frame.cells * 2 != out.num_spillslots {
        return Err("frame spill capacity disagrees with allocation".into());
    }
    let mut plan = Vec::new();
    for step in trace {
        let (src, dst) = match step {
            audit::Step::Original(inst) => {
                plan.push(Step::Original(inst));
                continue;
            }
            audit::Step::RedundantPairMove => continue,
            audit::Step::RedundantReload => {
                frame.check_site(frame.reload, "PLOAD")?;
                continue;
            }
            audit::Step::Move { src, dst } => (src, dst),
        };
        let (cell, access) = match (src, dst) {
            (Spill(_), Spill(_)) => return Err("stack-to-stack move".into()),
            (Spill(n), _) => {
                frame.check_site(frame.reload, "PLOAD")?;
                (
                    n,
                    Pload {
                        dst: dst.try_into()?,
                        address: SCRATCH,
                        disp: 0,
                    },
                )
            }
            (_, Spill(n)) => {
                frame.check_site(frame.store, "PSTORE")?;
                (
                    n,
                    Pstore {
                        src: src.try_into()?,
                        address: SCRATCH,
                        disp: 0,
                    },
                )
            }
            _ => {
                plan.push(Protected(Pmov {
                    dst: dst.try_into()?,
                    src: src.try_into()?,
                }));
                continue;
            }
        };
        let index = frame
            .spill_indices()
            .nth(cell)
            .ok_or("missing spill local")?;
        // PLOCAL returns the cell address. Its lifetime ends at the
        // immediately following access. Never cache it across an original op.
        plan.extend([
            Protected(Plocal {
                dst: SCRATCH,
                index,
            }),
            Protected(access),
        ]);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{allocate, Operand, Pressure, VReg, HIGH, LOW, PTR};

    #[test]
    fn scalar_spill_requires_live_non_pointer_local_and_free_scratch() {
        let mut frame = Frame::independent();
        assert_eq!(frame.scalar_slot(0).unwrap(), 0);
        assert!(frame.scalar_slot(1).is_err());
        frame.locals[0].flags = 3;
        assert!(frame.scalar_slot(0).is_err());
        frame.locals[0].flags = 1;
        frame.store.live = false;
        assert!(frame.scalar_slot(0).is_err());
        frame.store.live = true;
        frame.reload.busy = SCRATCH_MASK;
        assert!(frame.scalar_slot(0).is_err());
    }

    #[test]
    fn only_the_closed_image_has_a_merged_call_header() {
        let frame = Frame::fixture();
        let module = frame.module_metadata(&[100]).unwrap();
        let image = frame.metadata(100).unwrap();
        assert_eq!(module.len(), (8 + frame.locals.len() * 4 + 3) * 8);
        assert_eq!(&image[..module.len()], module);
        assert_eq!(&module[8..16], &7u64.to_le_bytes());
        let tail = [144u64, 1, 32, 0].map(u64::to_le_bytes);
        assert_eq!(&image[module.len()..], tail.as_flattened());
    }

    #[test]
    fn swap_requires_an_exact_second_pointer_cell() {
        let (f, out) = allocate(Pressure::swap()).unwrap();
        for (layout, index) in [(Layout::Shared, 2), (Layout::Independent, 4)] {
            for change in [
                |l: &mut Local| l.flags = 1,
                |l: &mut Local| l.offset = 16,
                |l: &mut Local| l.length = 8,
                |l: &mut Local| l.alignment = 8,
            ] {
                let mut frame = Frame::for_output(layout, &out).unwrap();
                assert_eq!(frame.spill_indices().nth(1), Some(index as u32));
                change(&mut frame.locals[index]);
                assert!(frame.metadata(128).is_err());
                assert!(lower(&f, &out, &frame).is_err());
            }
        }
        for frame in [Frame::fixture(), Frame::independent()] {
            assert!(lower(&f, &out, &frame).unwrap_err().contains("capacity"));
        }
    }

    #[test]
    fn call_storage_preserves_extents_and_the_frame_budget() {
        let mut frame = Frame::with_storage(2, 2, &[16, 48, 32]).unwrap();
        assert_eq!(frame.size_bytes(), 160);
        assert_eq!(frame.locals[4].length, 48);
        assert_eq!(frame.locals[5].offset, 112);
        frame.locals[4].length = 32;
        assert!(frame.check_layout().is_err());
        for n in [0, 15, 17, 4064, 4096] {
            assert!(Frame::with_storage(1, 1, &[n]).is_err());
        }
        assert!(Frame::with_storage(1, 1, &[4048]).is_ok());
    }

    #[test]
    fn independent_layout_rejects_aliases_and_extra_pointer_cells() {
        let mut frame = Frame::independent();
        frame.locals[3].offset = frame.locals[2].offset;
        assert!(frame.metadata(128).is_err());
        let mut frame = Frame::independent();
        frame.locals[2].flags = 3;
        assert!(frame.metadata(128).is_err());
    }

    #[test]
    fn emits_fresh_local_at_each_access_for_both_pair_orders() {
        use Instruction::*;
        use Step::{Original, Protected};
        for pair in [LOW, HIGH] {
            let mut input = Pressure::new();
            let b = VReg::new(1, PTR);
            input.0[2].1[0] = Operand::reg_fixed_def(b, pair);
            input.0[4].1[0] = Operand::reg_fixed_use(b, pair);
            let (f, out) = allocate(input).unwrap();
            let plan = lower(&f, &out, &Frame::fixture()).unwrap();
            assert!(
                matches!(plan.as_slice(),[
                Original(_),Protected(Pmov{dst:Pair(8),src:Pair(6)}),Original(_),
                Protected(Plocal{dst:10,index:1}),Protected(Pstore{src:Pair(8),address:10,disp:0}),
                Original(_),Original(_),Original(_),
                Protected(Plocal{dst:10,index:1}),Protected(Pload{dst,address:10,disp:0}),
                Original(_)
            ] if dst.0 as usize == pair.hw_enc()),
                "{plan:?}"
            );
        }
    }

    #[test]
    fn requires_the_exact_private_cell() {
        let (f, out) = allocate(Pressure::new()).unwrap();
        let changes: &[fn(&mut Frame)] = &[
            |x| x.locals.truncate(1),
            |x| x.locals[0].length = 17,
            |x| x.locals[1].flags = 1,
            |x| x.locals[1].flags = 2,
            |x| x.locals[1].offset = 8,
            |x| x.locals[1].offset = 32,
            |x| x.locals[1].length = 8,
            |x| x.locals[1].alignment = 8,
            |x| x.size = 16,
            |x| x.base += 1,
            |x| x.base = u64::MAX - 15,
        ];
        for change in changes {
            let mut frame = Frame::fixture();
            change(&mut frame);
            assert!(lower(&f, &out, &frame).is_err());
        }
    }

    #[test]
    fn checks_owner_and_liveness_again_at_reload() {
        let (f, out) = allocate(Pressure::new()).unwrap();
        let changes: &[fn(&mut Site)] = &[
            |s| s.live = false,
            |s| s.current.context += 1,
            |s| s.current.domain += 1,
            |s| s.current.activation += 1,
            |s| s.current.generation += 1,
        ];
        for change in changes {
            let mut frame = Frame::fixture();
            change(&mut frame.reload);
            assert!(lower(&f, &out, &frame).unwrap_err().starts_with("PLOAD:"));
            change(&mut frame.store);
            assert!(lower(&f, &out, &frame).unwrap_err().starts_with("PSTORE:"));
        }
    }

    #[test]
    fn either_busy_scratch_lane_blocks_each_access() {
        let (f, out) = allocate(Pressure::new()).unwrap();
        for lane in [10, 11] {
            let mut frame = Frame::fixture();
            frame.reload.busy = 1 << lane;
            assert!(lower(&f, &out, &frame).unwrap_err().starts_with("PLOAD:"));
            frame.store.busy = 1 << lane;
            assert!(lower(&f, &out, &frame).unwrap_err().starts_with("PSTORE:"));
        }
    }

    #[test]
    fn emits_b_move_between_definitions() {
        let (f, out) = allocate(Pressure::moving_b()).unwrap();
        let plan = lower(&f, &out, &Frame::fixture()).unwrap();
        assert!(matches!(&plan[5..8],
            [Step::Original(b), Step::Protected(Instruction::Pmov{dst:Pair(8),src:Pair(6)}), Step::Original(c)]
            if b.index()==2 && c.index()==3));
    }
}

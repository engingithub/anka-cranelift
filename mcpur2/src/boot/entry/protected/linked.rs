//! Standalone linked-function profile. Execute a sealed caller and leaf with
//! the ordinary MCPUR2 fetch, branch, call, register-tag and Fabric machinery.
//! No OS, syscall or ROM admission is implied by this test boundary.
use super::*;
mod heap;
pub mod supervisor;
pub(crate) mod switch;
const LR: usize = 14;
const TOP: u64 = 0x2000;

#[derive(Clone, Debug)]
struct Layout {
    start: u64,
    end: u64,
    // This profile admits only 16-byte locals. Pointer spills are reserved
    // and cannot be used as scalar input/output storage.
    scalar: Vec<bool>,
}

fn layouts(code: &[u8], metadata: &[u8]) -> Option<Vec<Layout>> {
    let (words, rest) = metadata.as_chunks::<8>();
    let mut fields = words.iter().copied().map(u64::from_le_bytes);
    if !rest.is_empty()
        || ![1345400887, 7, code.len() as u64, 2]
            .into_iter()
            .all(|w| fields.next() == Some(w))
    {
        return None;
    }
    let mut list = vec![];
    let mut cursor = 0;
    for i in 0..2u32 {
        let start = fields.next()?;
        let end = fields.next()?;
        let size = fields.next()?;
        let count = fields.next()?;
        if start != cursor
            || end <= start
            || end % 4 != 0
            || end > code.len() as u64
            || count == 0
            || count > 256
            || size != count * 16
            || code.get(start as usize..start as usize + 4)? != (0xb0000000 | i).to_le_bytes()
        {
            return None;
        }
        let mut scalar = vec![];
        for j in 0..count {
            if [fields.next()?, fields.next()?, fields.next()?] != [16 * j, 16, 16] {
                return None;
            }
            scalar.push(match fields.next()? {
                1 => true,
                3 => false,
                _ => return None,
            });
        }
        list.push(Layout { start, end, scalar });
        cursor = end;
    }
    (cursor == code.len() as u64 && fields.eq([0, 0, 0, 144, 1, 32, 0])).then_some(list)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Activation {
    index: usize,
    base: usize,
    fp: u64,
    lr: u64,
}

impl Activation {
    fn scalar(&self, layouts: &[Layout], p: Pointer) -> bool {
        p.local
            .checked_sub(self.base / 16)
            .and_then(|i| layouts[self.index].scalar.get(i))
            == Some(&true)
    }
}

pub struct Linked {
    owner: u64,
    cpu: Cpu,
    code: Fabric,
    stack: Fabric,
    heap: heap::Heap,
    layouts: Vec<Layout>,
    live: Vec<Activation>,
    // A PFRAME can only follow launch or a checked CALL. After PUNFRAME
    // only the corresponding RET is legal.
    pending: Option<usize>,
    leaving: bool,
}

impl Linked {
    pub(crate) fn valid_image(code: &[u8], metadata: &[u8]) -> bool {
        layouts(code, metadata)
            .is_some_and(|ls| ls.iter().map(|l| l.scalar.len()).sum::<usize>() <= 256)
    }

    pub fn load(
        code: &[u8],
        metadata: &[u8],
        entry: u64,
        inputs: [u64; 2],
    ) -> Result<Self, Failure> {
        let code_bank = Fabric::sealed_code(code).map_err(|_| Failure::Input)?;
        let layouts = layouts(code, metadata).ok_or(Failure::Invalid)?;
        let index = layouts
            .iter()
            .position(|l| l.start == entry)
            .ok_or(Failure::Destination)?;
        let stack = user_stack(0);
        let mut cpu = Cpu::new(entry, code_bank.generation());
        cpu.registers[SP] = TOP;
        cpu.registers[8..10].copy_from_slice(&inputs);
        Ok(Self {
            owner: 1,
            cpu,
            code: code_bank,
            stack,
            heap: heap::Heap::new(),
            layouts,
            live: vec![],
            pending: Some(index),
            leaving: false,
        })
    }

    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }
    pub fn stack(&self) -> &[u8] {
        &self.stack.images()[0].data
    }
    pub fn complete(&self) -> bool {
        self.leaving && self.live.is_empty() && self.cpu.call_depth() == 0
    }

    pub fn step(&mut self) -> Result<Step, Failure> {
        if self.complete() {
            return Err(Failure::Stopped);
        }
        let c = &mut self.cpu;
        let mut s = c.fetch(&mut self.code).map_err(Failure::Fetch)?;
        let w = s.word;
        let rd = ((w >> 22) & 15) as usize;
        let rs = ((w >> 18) & 15) as usize;
        let rt = ((w >> 14) & 15) as usize;
        let op = w >> 26;
        let gen = self.stack.generation();
        if c.frame.as_ref().is_some_and(|f| f.generation != gen) {
            return Err(Failure::Authority);
        }
        if let Some(index) = self.pending {
            let l = &self.layouts[index];
            if s.pc != l.start
                || w != 0xb0000000 | index as u32
                || c.call_depth() != self.live.len()
            {
                return Err(Failure::Authority);
            }
            let base = (c.registers[SP] as usize)
                .checked_sub(0x1000 + l.scalar.len() * 16)
                .ok_or(Failure::Stack)?;
            self.stack.images[0].initialized[base..base + l.scalar.len() * 16].fill(false);
            self.live.push(Activation {
                index,
                base,
                fp: c.registers[FP],
                lr: c.registers[LR],
            });
            c.frame.get_or_insert(Frame {
                owner: self.owner,
                generation: gen,
                parent_fp: 0,
                kinds: [None; 6],
                spill: [None; 2],
            });
            c.registers[SP] = 0x1000 + base as u64;
            c.registers[FP] = c.registers[SP];
            self.pending = None;
            c.pc += 4;
            return Ok(s);
        }
        if self.leaving {
            if w != 0xe0000000 {
                return Err(Failure::Authority);
            }
            common::execute(c, &self.code, &mut s)?;
            self.leaving = false;
            return Ok(s);
        }
        let a = self.live.last().ok_or(Failure::Authority)?;
        let l = &self.layouts[a.index];
        if !(l.start..l.end).contains(&s.pc) || c.call_depth() + 1 != self.live.len() {
            return Err(Failure::Destination);
        }
        let f = c.frame.as_ref().ok_or(Failure::Authority)?;
        match op {
            0x2d if w & 0x3c0000 == 0 => {
                let i = (w & 0x3ffff) as usize;
                // The linked profile admits the C02 private spill via R10:R11.
                if l.scalar.get(i) != Some(&true)
                    && !(i == 1 && rd == 10 && l.scalar.get(i) == Some(&false))
                {
                    return Err(Failure::Authority);
                }
                c.install(
                    rd,
                    Pointer {
                        local: a.base / 16 + i,
                        position: 0,
                    },
                )?;
            }
            0x26 if w & 0x3ffff == 0 => {
                let p = f.get(c, rs)?;
                self.heap.length(p)?;
                c.install(rd, p)?;
            }
            0x28 | 0x29 if w & 0x3ffff == 0 => {
                let cell = f.get(c, rs)?;
                let slot = self.live.len() - 1;
                let off = a.base + 16;
                if cell.position != 0 || cell.local * 16 != off || l.scalar.get(1) != Some(&false) {
                    return Err(Failure::Authority);
                }
                let tags = off / 8..off / 8 + 2;
                if op == 0x29 {
                    let ptr = f.get(c, rd)?;
                    if !a.scalar(&self.layouts, ptr) {
                        return Err(Failure::Authority);
                    }
                    let words = ptr.words(gen).map(u64::to_le_bytes);
                    transfer(&mut self.stack, off, 16, Some(words.as_flattened()))?;
                    self.stack.images[0].tags[tags].fill(true);
                    c.frame.as_mut().unwrap().spill[slot] = Some(ptr);
                } else {
                    Frame::pair(rd)?;
                    let ptr = f.spill[slot].ok_or(Failure::Authority)?;
                    if !a.scalar(&self.layouts, ptr)
                        || self.stack.images[0].tags[tags].contains(&false)
                        || self.stack.images[0].initialized[off..off + 16].contains(&false)
                        || transfer(&mut self.stack, off, 16, None)?
                            != ptr.words(gen).map(u64::to_le_bytes).as_flattened()
                    {
                        return Err(Failure::Authority);
                    }
                    c.install(rd, ptr)?;
                }
            }
            0x27 if w & 0x3fff == 0 && rt <= 12 && !c.tagged(rt) => {
                let mut p = f.get(c, rs)?;
                let length = self.heap.length(p)? as u64;
                p.position = (p.position as u64)
                    .checked_add_signed(c.registers[rt] as i64)
                    .filter(|n| *n <= length)
                    .ok_or(Failure::Authority)? as usize;
                c.install(rd, p)?;
            }
            0x2a | 0x2b if w & 0x3fffc == 0 && rd <= 12 => {
                let p = f.get(c, rs)?;
                let width = 1usize << (w & 3);
                if p.position + width > self.heap.length(p)? || p.position % width != 0 {
                    return Err(Failure::Authority);
                }
                let (bank, off) = if p.local >= heap::FIRST {
                    self.heap.access(p)?
                } else {
                    if !self.live.iter().any(|a| a.scalar(&self.layouts, p)) {
                        return Err(Failure::Authority);
                    }
                    (&mut self.stack, p.local * 16 + p.position)
                };
                if op == 0x2b {
                    if c.tagged(rd) {
                        return Err(Failure::Authority);
                    }
                    transfer(
                        bank,
                        off,
                        width,
                        Some(&c.registers[rd].to_le_bytes()[..width]),
                    )?;
                } else {
                    if bank.images()[0].initialized[off..off + width].contains(&false) {
                        return Err(Failure::Authority);
                    }
                    let mut bytes = [0; 8];
                    bytes[..width].copy_from_slice(&transfer(bank, off, width, None)?);
                    let value = u64::from_le_bytes(bytes);
                    c.clear_kind(rd);
                    c.registers[rd] = value;
                    s.write = Some((rd, value));
                }
            }
            0x2e if w == 0xb8000000 => {
                if s.pc + 8 > l.end
                    || self.code.images()[0].data[s.pc as usize + 4..s.pc as usize + 8]
                        != 0xe0000000u32.to_le_bytes()
                {
                    return Err(Failure::Authority);
                }
                let size = l.scalar.len() * 16;
                transfer(&mut self.stack, a.base, size, Some(&vec![0; size]))?;
                self.stack.images[0].tags[a.base / 8..(a.base + size) / 8].fill(false);
                c.frame.as_mut().unwrap().spill[self.live.len() - 1] = None;
                // Retire aliases before a later activation can reuse these
                // addresses. Pointers into the live parent retain authority.
                for tag in &mut c.frame.as_mut().unwrap().kinds {
                    if tag.is_some_and(|p| (a.base..a.base + size).contains(&(16 * p.local))) {
                        *tag = None;
                    }
                }
                c.registers[SP] += size as u64;
                c.registers[FP] = a.fp;
                c.registers[LR] = a.lr;
                self.live.pop();
                if self.live.is_empty() {
                    c.frame = None;
                }
                self.leaving = true;
            }
            0x32 if self.live.len() == 1 && s.pc + 4 < l.end => {
                let offset = (((w << 10) as i32) >> 10) as i64;
                let target =
                    s.pc.checked_add_signed(offset * 4)
                        .ok_or(Failure::Destination)?;
                let index = self
                    .layouts
                    .iter()
                    .position(|b| b.start == target)
                    .filter(|i| *i != a.index)
                    .ok_or(Failure::Destination)?;
                common::execute(c, &self.code, &mut s)?;
                self.pending = Some(index);
                return Ok(s);
            }
            0x16 if rd <= 12 => {
                common::execute(c, &self.code, &mut s)?;
                c.clear_kind(rd);
                return Ok(s);
            }
            0x15 if !c.tagged(rs) => {
                common::execute(c, &self.code, &mut s)?;
                return Ok(s);
            }
            0x30 => {
                let mut next = c.clone();
                common::execute(&mut next, &self.code, &mut s)?;
                if !(l.start..l.end).contains(&next.pc) {
                    return Err(Failure::Destination);
                }
                *c = next;
                return Ok(s);
            }
            _ => return Err(Failure::Authority),
        }
        c.pc += 4;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const IMAGE: &[u8] = include_bytes!("../../../../../docs/evidence/k2/encoder-first.bin");

    #[test]
    fn scheduler_checks_authority_at_every_field() {
        const PROCESS: &[u8] =
            include_bytes!("../../../../../docs/evidence/k2/predicate-first.bin");
        for pc in (4..=144).step_by(20) {
            check_access(PROCESS, 204, 208, 180, pc, if pc == 4 { 0 } else { 6 });
        }
    }

    #[test]
    fn linked_access_requires_live_tags_and_stack_generation() {
        for (pc, pair) in [(4, 0), (24, 6), (28, 2)] {
            check_access(IMAGE, 196, 200, 140, pc, pair);
        }
    }

    fn check_access(image: &[u8], end: usize, metadata: usize, entry: u64, pc: u64, pair: usize) {
        for stale in [false, true] {
            let mut m = Linked::load(&image[..end], &image[metadata..], entry, [0, 42]).unwrap();
            for _ in 0..60 {
                if m.cpu.pc == pc {
                    break;
                }
                m.step().unwrap();
            }
            assert_eq!(m.cpu.pc, pc);
            assert!(m.cpu.tagged(pair));
            if stale {
                m.stack.generation += 1;
            } else {
                m.cpu.clear_kind(pair);
            }
            let before = m.cpu.clone();
            let stack = m.stack.clone();
            assert_eq!(m.step(), Err(Failure::Authority));
            assert_eq!(before, m.cpu);
            assert_eq!(stack, m.stack);
        }
    }
}

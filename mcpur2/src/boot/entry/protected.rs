//! One root frame, manifest 0, for ROM3 v2. The register words are
//! inspectable bits. Only the hidden pair kind can authorize an access.
use super::*;
pub(crate) mod byte;
pub mod linked;
pub mod replay;
pub mod at08;

const FP: usize = 13;
const BASE: usize = 0xfe0; // last 32 bytes of the 4 KiB user stack
const CURSOR: u64 = 0x1000 + BASE as u64;
const CELL: usize = BASE + 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pointer {
    local: usize,
    position: usize,
}

impl Pointer {
    fn words(self, generation: u64) -> [u64; 2] {
        [
            (generation << 32) | (self.local + 1) as u64,
            self.position as u64,
        ]
    }
    fn offset(self, delta: i64, width: usize, local: usize) -> Result<usize, Failure> {
        let pos = (self.position as u64)
            .checked_add_signed(delta)
            .ok_or(Failure::Authority)?;
        if self.local != local || pos > 16 || width > 16 - pos as usize || pos % width as u64 != 0 {
            return Err(Failure::Authority);
        }
        Ok(BASE + 16 * local + pos as usize)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    owner: u64,
    generation: u64,
    parent_fp: u64,
    kinds: [Option<Pointer>; 6],
    spill: [Option<Pointer>; 2],
}

impl Frame {
    fn pair(reg: usize) -> Result<usize, Failure> {
        if reg > 10 || reg & 1 != 0 {
            return Err(Failure::Authority);
        }
        Ok(reg / 2)
    }
    fn get(&self, cpu: &Cpu, reg: usize) -> Result<Pointer, Failure> {
        let p = self.kinds[Self::pair(reg)?].ok_or(Failure::Authority)?;
        if cpu.registers[reg..reg + 2] != p.words(self.generation) {
            return Err(Failure::Authority);
        }
        Ok(p)
    }
}

impl Cpu {
    pub fn tagged(&self, reg: usize) -> bool {
        reg < 12
            && self
                .frame
                .as_ref()
                .is_some_and(|f| f.kinds[reg / 2].is_some())
    }
    pub(crate) fn clear_kind(&mut self, reg: usize) {
        if let Some(f) = &mut self.frame {
            if reg < 12 {
                f.kinds[reg / 2] = None;
            }
        }
    }
    fn install(&mut self, rd: usize, p: Pointer) -> Result<(), Failure> {
        let pair = Frame::pair(rd)?;
        let f = self.frame.as_mut().ok_or(Failure::Authority)?;
        self.registers[rd..rd + 2].copy_from_slice(&p.words(f.generation));
        f.kinds[pair] = Some(p);
        Ok(())
    }
}

// One Fabric transaction for a whole value, including a 16-byte spill.
// Only this decoder can address frame storage. No raw LD/ST or DMA alias.
pub(super) fn transfer(
    stack: &mut Fabric,
    off: usize,
    len: usize,
    data: Option<&[u8]>,
) -> Result<Vec<u8>, Failure> {
    let op = if data.is_some() {
        Access::Write
    } else {
        Access::Read
    };
    let t = stack
        .issue(Port::Cpu, stack.generation(), op, off, len)
        .map_err(|_| Failure::Stack)?;
    stack.prepare(t).map_err(|_| Failure::Stack)?;
    stack.finish(t, data).map_err(|_| Failure::Stack)
}

impl Machine {
    pub(super) fn integrated(&self) -> bool {
        self.handoff.as_ref().is_some_and(|h| h.integrated)
    }

    // This read-only aperture is reachable only after service authentication.
    // Its source is the frozen user frame. No guest-supplied physical address.
    pub(super) fn request_word(&mut self, addr: u64) -> Result<u64, Failure> {
        let c = &self.user;
        if c.tagged(6) {
            return Err(Failure::Authority);
        }
        if addr == 0x9068 {
            return Ok(c.registers[6]);
        }
        let frame = c.frame.as_ref().ok_or(Failure::Authority)?;
        let stack = self.stack.as_mut().ok_or(Failure::Stack)?;
        if frame.owner != self.context || frame.generation != stack.generation() {
            return Err(Failure::Authority);
        }
        let ptr = frame.get(c, 8)?;
        let off = ptr.offset(0, 1, 0)?;
        let prefix = stack.images()[0].initialized[off..CELL]
            .iter()
            .take_while(|b| **b)
            .count();
        if addr == 0x9070 {
            return Ok(prefix as u64);
        }
        let index = ((addr - 0x9080) / 8) as usize;
        if index >= prefix || index as u64 >= c.registers[6] {
            return Err(Failure::Authority);
        }
        Ok(transfer(stack, off + index, 1, None)?[0].into())
    }

    pub(super) fn protected_step(&mut self, mut step: Step) -> Result<Trace, Failure> {
        let marked = self.handoff.as_ref().is_some_and(|h| h.byte_access);
        if marked || self.text.byte_sites.is_some() {
            if !marked {
                return Err(Failure::Authority);
            }
            return self.byte_step(step);
        }
        let word = step.word;
        let op = word >> 26;
        let rd = ((word >> 22) & 15) as usize;
        let rs = ((word >> 18) & 15) as usize;
        let rt = ((word >> 14) & 15) as usize;
        let disp = (((word << 14) as i32) >> 14) as i64;
        let integrated = self.integrated();
        let admission = self.handoff.as_ref().is_some_and(|h| h.admission);
        let close = if admission {
            144
        } else if integrated {
            148
        } else {
            48
        };
        let c = &mut self.user;
        let stack = self.stack.as_mut().ok_or(Failure::Stack)?;
        let mut store = None;
        // These offsets are part of the selected development manifest.
        if admission && step.pc >= 152 {
            // A single scalar leaf with one inaccessible local. It cannot
            // inspect the caller's capabilities or invoke a service.
            let frame = c.frame.as_ref().ok_or(Failure::Authority)?;
            if frame.owner != self.context
                || frame.generation != stack.generation()
                || c.call_depth() != 1
            {
                return Err(Failure::Authority);
            }
            match (step.pc, word) {
                (152, 0xb0000001) if c.registers[SP] == CURSOR && c.registers[FP] == CURSOR => {
                    c.registers[SP] -= 16;
                    c.registers[FP] -= 16;
                }
                (156, 0x58000001) if c.registers[SP] == CURSOR - 16 => {
                    common::execute(c, &self.text, &mut step)?;
                    c.clear_kind(0);
                }
                (160, 0xb8000000) if c.registers[SP] == CURSOR - 16 => {
                    transfer(stack, BASE - 16, 16, Some(&[0; 16]))?;
                    c.registers[SP] = CURSOR;
                    c.registers[FP] = CURSOR;
                }
                (164, 0xe0000000) if c.registers[SP] == CURSOR => {
                    common::execute(c, &self.text, &mut step)?
                }
                _ => return Err(Failure::Authority),
            }
        } else if step.pc == if admission { 0 } else { 4 } {
            if word != 0xb0000000 || c.frame.is_some() || c.registers[SP] != 0x2000 {
                return Err(Failure::Authority);
            }
            if integrated {
                // Scrubbed stack backing is not proof that the caller
                // initialized a byte of this frame's output buffer.
                stack.images[0].initialized[BASE..CELL].fill(false);
            }
            c.frame = Some(Frame {
                owner: self.context,
                generation: stack.generation(),
                parent_fp: c.registers[FP],
                kinds: [None; 6],
                spill: [None; 2],
            });
            c.registers[SP] = CURSOR;
            c.registers[FP] = CURSOR;
        } else if step.pc == close + 4 && word == 0xf8000000 && c.frame.is_none() {
            step = c.scalar(step).map_err(Failure::User)?;
            self.phase = Phase::Halted;
        } else {
            let f = c.frame.as_ref().ok_or(Failure::Authority)?;
            if f.owner != self.context
                || f.generation != stack.generation()
                || c.registers[SP] != CURSOR
                || c.registers[FP] != CURSOR
                || (step.pc == close && word != 0xb8000000)
            {
                return Err(Failure::Authority);
            }
            match op {
                0x32 if admission && step.pc == 68 && word == 0xc8000015 && c.call_depth() == 0 => {
                    common::execute(c, &self.text, &mut step)?
                }
                0x2e if step.pc == close => {
                    let fp = f.parent_fp;
                    transfer(stack, BASE, 32, Some(&[0; 32]))?;
                    c.frame = None;
                    c.registers[SP] = 0x2000;
                    c.registers[FP] = fp;
                }
                0x2d if rs == 0 && (0..=1).contains(&disp) => {
                    c.install(
                        rd,
                        Pointer {
                            local: disp as usize,
                            position: 0,
                        },
                    )?;
                }
                0x26 if word & 0x3ffff == 0 => c.install(rd, f.get(c, rs)?)?,
                0x27 if word & 0x3fff == 0 && rt <= 12 && !c.tagged(rt) => {
                    let mut p = f.get(c, rs)?;
                    let pos = (p.position as u64)
                        .checked_add_signed(c.registers[rt] as i64)
                        .filter(|v| *v <= 16)
                        .ok_or(Failure::Authority)?;
                    p.position = pos as usize;
                    c.install(rd, p)?;
                }
                0x29 => {
                    let ptr = f.get(c, rd)?;
                    let off = f.get(c, rs)?.offset(disp, 16, 1)?;
                    let [a, b] = ptr.words(f.generation);
                    let mut bytes = [0; 16];
                    bytes[..8].copy_from_slice(&a.to_le_bytes());
                    bytes[8..].copy_from_slice(&b.to_le_bytes());
                    transfer(stack, off, 16, Some(&bytes))?;
                    stack.images[0].tags[CELL / 8..CELL / 8 + 2].fill(true);
                    c.frame.as_mut().unwrap().spill[0] = Some(ptr);
                    store = Some((stack.base() + off, a));
                }
                0x28 => {
                    Frame::pair(rd)?;
                    let off = f.get(c, rs)?.offset(disp, 16, 1)?;
                    let ptr = f.spill[0].ok_or(Failure::Authority)?;
                    if !stack.images[0].tags[CELL / 8..CELL / 8 + 2]
                        .iter()
                        .all(|b| *b)
                    {
                        return Err(Failure::Authority);
                    }
                    let bytes = transfer(stack, off, 16, None)?;
                    let [a, b] = ptr.words(f.generation);
                    if bytes[..8] != a.to_le_bytes() || bytes[8..] != b.to_le_bytes() {
                        return Err(Failure::Authority);
                    }
                    c.install(rd, ptr)?;
                }
                0x2a | 0x2b if word & 0x3fffc == 0 && rd <= 12 => {
                    let width = 1usize << (word & 3);
                    let off = f.get(c, rs)?.offset(0, width, 0)?;
                    if op == 0x2b {
                        if c.tagged(rd) {
                            return Err(Failure::Authority);
                        }
                        let bytes = c.registers[rd].to_le_bytes();
                        transfer(stack, off, width, Some(&bytes[..width]))?;
                        store = Some((stack.base() + off, c.registers[rd]));
                    } else {
                        let mut bytes = [0; 8];
                        bytes[..width].copy_from_slice(&transfer(stack, off, width, None)?);
                        c.clear_kind(rd);
                        c.registers[rd] = u64::from_le_bytes(bytes);
                        step.write = Some((rd, c.registers[rd]));
                    }
                }
                0x39 if word & 0x03ffff00 == 0 => self.enter(Cause::Trap(word as u8))?,
                0x16 | 0x18 if rd <= 12 && (op == 0x16 || (!c.tagged(rs) && !c.tagged(rt))) => {
                    common::execute(c, &self.text, &mut step)?;
                    c.clear_kind(rd);
                }
                _ => return Err(Failure::Authority),
            }
        }
        // TRAP retains the interrupted PC. Scalar instructions and HALT
        // already applied their own PC rules.
        if self.phase == Phase::User && self.user.pc == step.pc {
            self.user.pc += 4;
        }
        Ok(Trace {
            instruction: step,
            domain: self.user_domain(),
            store,
            after: self.phase,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(pc: u64) -> Machine {
        let (_, mut m) = DevelopmentBoard {
            devices: 31,
            ..Default::default()
        }
        .reset(include_bytes!("../../../evidence/fabric.rom"))
        .unwrap()
        .enter(64)
        .unwrap();
        for _ in 0..40 {
            m.deliver_pending().unwrap();
            if m.phase == Phase::User && m.user.pc == pc {
                return m;
            }
            m.step().unwrap();
        }
        panic!("missing instruction")
    }

    #[test]
    fn forged_or_stale_spill_cannot_publish() {
        for corrupt in 0..7 {
            // For a stale frame, try the first PLOCAL before any pair
            // exists. A later word comparison could mask a missing guard.
            let mut m = fixture(if corrupt == 4 { 8 } else { 36 });
            let image = &mut m.stack.as_mut().unwrap().images[0];
            let f = m.user.frame.as_mut().unwrap();
            match corrupt {
                0 | 1 => image.tags[CELL / 8 + corrupt] = false,
                2 => image.data[CELL] ^= 1,
                3 => image.data[CELL + 8] ^= 1,
                4 => f.generation -= 1,
                5 => f.owner += 1,
                _ => m.user.registers[4] ^= 1,
            }
            let before = m.user.clone();
            assert_eq!(m.step(), Err(Failure::Authority));
            assert_eq!(m.user, before);
        }
    }

    #[test]
    fn invalidate_at_return_publication() {
        let mut m = fixture(32);
        m.step().unwrap();
        for _ in 0..11 {
            m.step().unwrap();
        }
        let before = m.saved().unwrap().1.clone();
        m.injection = Some(Failure::Publication);
        assert_eq!(m.step(), Err(Failure::Publication));
        assert_eq!(m.saved().unwrap().1, &before);
        assert!(before.tagged(4));
        assert!(m.active().is_none());
    }
}

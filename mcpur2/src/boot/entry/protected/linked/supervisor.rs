//! K3 development board. The user bank is frozen across the trap. A second
//! CPU register bank executes the sealed supervisor at a distinct virtual base.
//! ERET publishes a scalar reply, a checked output or a protected heap reply.
use super::*;

const TEXT: u64 = 0x4000;
const PORT: u64 = 0x5000;
const TRAP: u32 = 0xe4000000;
const ERET: u32 = 0xe8000000;

pub struct Service {
    user: Linked,
    supervisor: Cpu,
    text: Fabric,
    vector: u64,
    reset: bool,
    event: Option<u64>,
    halted: bool,
    page: [u64; 512],
    used: u64,
    reads: u64,
    revoke_after: u64,
    output: Vec<u8>,
}

impl Service {
    pub fn new(
        mut user: Linked,
        kernel: &[u8],
        vector: u64,
        descriptor: [u64; 8],
        args: [u64; 4],
        used: u64,
        revoke_after: u64,
    ) -> Result<Self, Failure> {
        if vector == 0
            || vector % 4 != 0
            || vector >= kernel.len() as u64
            || kernel.len() % 4 != 0
            || user.pending.is_none()
            || !user.live.is_empty()
        {
            return Err(Failure::Input);
        }
        let text = Fabric::sealed_code(kernel).map_err(|_| Failure::Input)?;
        let mut page = [0; 512];
        page[..8].copy_from_slice(&descriptor);
        for (reg, value) in [0, 1, 4, 5].into_iter().zip(args) {
            user.cpu.registers[reg] = value;
        }
        Ok(Self {
            user,
            supervisor: Cpu::new(0, text.generation()),
            text,
            vector,
            reset: true,
            event: None,
            halted: false,
            page,
            used,
            reads: 0,
            revoke_after,
            output: Vec::new(),
        })
    }
    pub fn output(&self) -> &[u8] {
        &self.output
    }
    /// Address of the next instruction in the active bank.
    pub fn active_pc(&self) -> u64 {
        if self.reset || self.event.is_some() {
            TEXT + self.supervisor.pc
        } else {
            self.user.cpu.pc
        }
    }

    pub fn user(&self) -> &Linked {
        &self.user
    }
    pub fn status(&self) -> u8 {
        if self.halted {
            if self.reset {
                2
            } else {
                3
            }
        } else if self.user.complete() {
            1
        } else {
            0
        }
    }
    // The event port accepts only an initialized, current stack span.
    // Recheck the entire request on every byte and at publication.
    fn span(&self) -> Option<usize> {
        let c = &self.user.cpu;
        let f = c.frame.as_ref()?;
        if self.event.is_none()
            || f.generation != self.user.stack.generation()
            || (self.revoke_after != 0 && self.reads >= self.revoke_after)
        {
            return None;
        }
        let p = f.get(c, 2).ok()?;
        let len = usize::try_from(c.registers[4]).ok()?;
        let off = p.local * 16 + p.position;
        if len > 8
            || p.position + len > 16
            || !self
                .user
                .live
                .iter()
                .any(|a| a.scalar(&self.user.layouts, p))
            || self.user.stack.images()[0].initialized[off..off + len].contains(&false)
        {
            return None;
        }
        Some(off)
    }

    fn load(&mut self, index: usize) -> Result<u64, Failure> {
        match index {
            0..=7 if self.reset => Ok(self.page[index]),
            0..=9 if self.event.is_some() => Ok(self.page[index]),
            10 | 32..=40 if self.event.is_some() => Ok(self.span().is_some() as u64),
            11..=18 if self.event.is_some() => {
                let off = self.span().ok_or(Failure::Authority)?;
                if index - 11 >= self.user.cpu.registers[4] as usize {
                    return Err(Failure::Authority);
                }
                let v = transfer(&mut self.user.stack, off + index - 11, 1, None)?[0];
                self.reads += 1;
                Ok(v as u64)
            }
            48..=511 => Ok(self.page[index]),
            _ => Err(Failure::Authority),
        }
    }

    pub fn step(&mut self) -> Result<Step, Failure> {
        if self.status() != 0 {
            return Err(Failure::Stopped);
        }
        let result = self.execute();
        if result.is_err() {
            self.halted = true;
        }
        result
    }

    fn execute(&mut self) -> Result<Step, Failure> {
        if !self.reset && self.event.is_none() {
            let pc = self.user.cpu.pc as usize;
            if self.user.code.images()[0].data.get(pc..pc + 4) != Some(&TRAP.to_le_bytes()) {
                return self.user.step();
            }
            let s = self
                .user
                .cpu
                .fetch(&mut self.user.code)
                .map_err(Failure::Fetch)?;
            let a = self.user.live.last().ok_or(Failure::Authority)?;
            let l = &self.user.layouts[a.index];
            if self.user.pending.is_some()
                || self.user.leaving
                || s.pc < l.start
                || s.pc + 4 >= l.end
            {
                return Err(Failure::Authority);
            }
            self.event = Some(s.pc + 4);
            self.supervisor = Cpu::new(self.vector, self.text.generation());
            self.page.fill(0);
            self.page[..6].copy_from_slice(&self.user.cpu.registers[..6]);
            for i in 0..3 {
                self.page[6 + i] = self.user.cpu.tagged(2 * i) as u64;
            }
            self.page[9] = self.used;
            self.reads = 0;
            return Ok(s);
        }

        let mut s = self
            .supervisor
            .fetch(&mut self.text)
            .map_err(Failure::Fetch)?;
        if self.reset != (s.pc < self.vector) {
            return Err(Failure::Destination);
        }
        let w = s.word;
        match w {
            0xf8000000 => self.halted = true,
            ERET => {
                let resume = self.event.ok_or(Failure::Authority)?;
                let count = self.page[27];
                if resume != self.user.cpu.pc + 4
                    || count > 8
                    || (count != 0
                        && (self.span().is_none()
                            || count != self.user.cpu.registers[4]
                            || count != self.supervisor.registers[0]
                            || self.page[19..19 + count as usize].iter().any(|v| *v > 255)))
                {
                    return Err(Failure::Authority);
                }
                if self.page[29] != 0 {
                    if count != 0 {
                        return Err(Failure::Authority);
                    }
                    self.user.heap_reply(self.page[29], self.page[30])?;
                } else {
                    self.output
                        .extend(self.page[19..19 + count as usize].iter().map(|&v| v as u8));
                    self.user.cpu.clear_kind(0);
                    self.user.cpu.registers[0] = self.supervisor.registers[0];
                }
                self.user.cpu.pc = resume;
                self.event = None;
            }
            _ if matches!(w >> 26, 0x20 | 0x21) => {
                let address = common::address(&self.supervisor, w).ok_or(Failure::Authority)?;
                if !(PORT..PORT + 4096).contains(&address) || address % 8 != 0 {
                    return Err(Failure::Authority);
                }
                let i = ((address - PORT) / 8) as usize;
                let rd = ((w >> 22) & 15) as usize;
                if w >> 26 == 0x20 {
                    let value = self.load(i)?;
                    self.supervisor.registers[rd] = value;
                    s.write = Some((rd, value));
                } else {
                    let value = self.supervisor.registers[rd];
                    match i {
                        28 if self.reset && value == 1 => self.reset = false,
                        19..=27 | 29 | 30 if self.event.is_some() => self.page[i] = value,
                        48..=511 => self.page[i] = value,
                        _ => return Err(Failure::Authority),
                    }
                }
                self.supervisor.pc += 4;
            }
            _ if matches!(w >> 26, 2 | 9 | 0x15 | 0x16 | 0x30) => {
                common::execute(&mut self.supervisor, &self.text, &mut s)?
            }
            _ => return Err(Failure::Handler(w)),
        }
        s.pc += TEXT;
        Ok(s)
    }
}

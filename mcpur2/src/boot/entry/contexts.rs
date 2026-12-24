//! K4 scalar and protected context banks. The guest writes timer reload, grant owner
//! and context selection. Hardware has no process state or syscall table.
use super::protected::{linked::switch::Jobs, transfer};
use super::*;
const PORT: u64 = 0x5000;
const DATA: u64 = 0x6000;
const TRAP: u32 = 0xe4000000;
const ERET: u32 = 0xe8000000;

mod launch;
pub struct Contexts {
    launch: Option<launch::Launch>,
    replies: bool,
    jobs: Option<Box<Jobs>>,
    text: Fabric,
    limits: [u64; 4],
    banks: [Cpu; 3],
    started: [bool; 3],
    pending: [bool; 3],
    slot: usize,
    selected: Option<usize>,
    page: [u64; 512],
    memory: Option<Fabric>,
    ticks: u64,
    interrupts: u64,
    halted: bool,
}
impl Contexts {
    pub fn new(image: &[u8], entries: [u64; 2], reload: u64, input: u64) -> Result<Self, Failure> {
        let limits = [0, entries[0], entries[1], image.len() as u64];
        if limits.windows(2).any(|a| a[0] >= a[1] || a[1] % 4 != 0) {
            return Err(Failure::Input);
        }
        Self::provision(image, limits, reload, input, None)
    }
    pub fn protected(kernel: &[u8], users: [Linked; 2], reload: u64) -> Result<Self, Failure> {
        if kernel.len() % 4 != 0 {
            return Err(Failure::Input);
        }
        Self::provision(
            kernel,
            [0, kernel.len() as u64, 0, 0],
            reload,
            0,
            Some(Box::new(Jobs::admit(users)?)),
        )
    }
    /// Trusted lab launch. Users cannot configure the reply selector or inputs.
    pub fn blocking(
        kernel: &[u8],
        users: [Linked; 2],
        reload: u64,
        args: [[u64; 6]; 2],
        first: u64,
        revoke: bool,
    ) -> Result<Self, Failure> {
        let mut b = Self::protected(kernel, users, reload)?;
        b.jobs.as_mut().unwrap().configure(args, 38);
        b.replies = true;
        b.page[46] = first;
        b.page[47] = revoke as u64;
        Ok(b)
    }
    fn provision(
        image: &[u8],
        limits: [u64; 4],
        reload: u64,
        input: u64,
        jobs: Option<Box<Jobs>>,
    ) -> Result<Self, Failure> {
        let text = Fabric::sealed_code(image).map_err(|_| Failure::Input)?;
        let banks = std::array::from_fn(|i| {
            let mut c = Cpu::new(limits[i], text.generation());
            c.registers[8] = input;
            c
        });
        let mut page = [0; 512];
        page[2] = reload;
        Ok(Self {
            launch: None,
            replies: false,
            jobs,
            text,
            limits,
            banks,
            started: [true, false, false],
            pending: [false; 3],
            slot: 0,
            selected: None,
            page,
            memory: None,
            ticks: 0,
            interrupts: 0,
            halted: false,
        })
    }
    pub fn active_user(&self) -> Option<(usize, &Linked)> {
        self.jobs.as_ref()?.user(self.slot).map(|u| (self.slot, u))
    }
    pub fn pc(&self) -> u64 {
        if let Some((_, u)) = self.active_user() {
            return u.cpu().pc;
        }
        self.banks[self.slot].pc
    }
    pub fn registers(&self) -> &[u64; 512] {
        &self.page
    }
    pub fn interrupts(&self) -> u64 {
        self.interrupts
    }
    pub fn quiescent(&self) -> bool {
        self.slot == 0 && self.halted && self.memory.is_none() && !self.pending.contains(&true)
    }
    pub fn halted(&self) -> bool {
        self.halted
    }
    fn capture(&mut self, timer: bool) {
        let i = self.slot;
        self.page[0] = i as u64;
        self.page[1] = timer as u64;
        let offset = 4 + 4 * i;
        let regs = self
            .active_user()
            .map_or(&self.banks[i], |(_, u)| u.cpu())
            .registers;
        self.page[offset..offset + 3].copy_from_slice(&regs[..3]);
        if self.replies {
            let j = self.jobs.as_ref().unwrap();
            self.page[34] = u64::from(j.user(i).unwrap().authority().0 & 7 != 0);
            self.page[35..41].copy_from_slice(&regs[..6]);
            self.page[41] = j.ticket(i);
        }
        self.pending[i] = true;
        self.slot = 0;
        if self.launch.is_some() {
            self.banks[0] = Cpu::new(0, self.text.generation());
        }
        self.banks[0].pc = 0;
        self.interrupts += timer as u64;
    }
    fn control(&mut self, index: usize, value: u64) -> Result<(), Failure> {
        if self.launch.is_some() {
            match index {
                4 | 6 | 7 | 15 | 75..=80 => return Err(Failure::Authority),
                64 => return self.command(value),
                _ => {}
            }
        }
        match index {
            34..=41 | 46 | 47 if self.replies => return Err(Failure::Authority),
            42 if self.replies => {
                self.jobs.as_mut().unwrap().complete(
                    self.page[45] as usize,
                    value,
                    [self.page[43], self.page[44]],
                )?;
            }
            0..=2 => return Err(Failure::Authority),
            4 => {
                if value == 0 {
                    let mut f = self.memory.take().ok_or(Failure::Authority)?;
                    f.destroy();
                    f.release().map_err(|_| Failure::Authority)?;
                } else {
                    if value > 2 || self.memory.is_some() {
                        return Err(Failure::Authority);
                    }
                    let mut f = Fabric::new(8, false);
                    transfer(&mut f, 0, 8, Some(&[0; 8]))?;
                    self.memory = Some(f);
                }
            }
            // Retirement consumes a saved event without resuming its code.
            // Require the guest to revoke its grant before discarding a bank.
            15 => {
                if !(1..=2).contains(&value)
                    || self.page[4] == value
                    || !self.pending[value as usize]
                {
                    return Err(Failure::Continuation);
                }
                let j = value as usize;
                if let Some(jobs) = self.jobs.as_mut() {
                    jobs.discard(j)?;
                }
                self.banks[j] = Cpu::new(0, self.text.generation());
                self.pending[j] = false;
                self.page[4 + 4 * j..7 + 4 * j].fill(0);
            }
            7 => {
                if !(1..=2).contains(&value) || self.selected.is_some() {
                    return Err(Failure::Continuation);
                }
                let i = value as usize;
                if !self.started[i] {
                    self.started[i] = true;
                    self.slot = i;
                    self.ticks = 0;
                } else if self.pending[i] {
                    self.selected = Some(i);
                } else {
                    return Err(Failure::Continuation);
                }
            }
            _ => {}
        }
        self.page[index] = value;
        Ok(())
    }
    pub fn step(&mut self) -> Result<Step, Failure> {
        if self.halted {
            return Err(Failure::Stopped);
        }
        let result = self.execute();
        if result.is_err() {
            self.halted = true;
        }
        result
    }
    fn execute(&mut self) -> Result<Step, Failure> {
        let i = self.slot;
        if i != 0 {
            if let Some(jobs) = self.jobs.as_mut() {
                let (step, trap) = jobs.step(i)?;
                self.ticks += 1;
                if trap || (self.page[6] != 0 && self.ticks >= self.page[6]) {
                    jobs.suspend(i, trap)?;
                    self.capture(!trap);
                }
                return Ok(step);
            }
        }
        let c = &mut self.banks[i];
        if !(self.limits[i]..self.limits[i + 1]).contains(&c.pc) {
            return Err(Failure::Destination);
        }
        let mut s = c.fetch(&mut self.text).map_err(Failure::Fetch)?;
        let w = s.word;
        let op = w >> 26;
        if self.selected.is_some() && w != ERET {
            return Err(Failure::Continuation);
        }
        match w {
            TRAP if i != 0 => {
                c.pc += 4;
                self.capture(false);
                return Ok(s);
            }
            ERET if i == 0 => {
                let j = self.selected.ok_or(Failure::Continuation)?;
                if !self.pending[j] {
                    return Err(Failure::Continuation);
                }
                // A protected timer restores the private bank unchanged.
                // No supervisor word can substitute for a captured tag.
                if let Some(jobs) = self.jobs.as_mut() {
                    jobs.resume(j)?;
                } else {
                    let offset = 4 + 4 * j;
                    self.banks[j].registers[..3].copy_from_slice(&self.page[offset..offset + 3]);
                }
                self.selected = None;
                self.pending[j] = false;
                self.slot = j;
                self.ticks = 0;
            }
            0xf8000000 if i == 0 => {
                if self.launch.as_ref().is_some_and(launch::Launch::live)
                    || self.memory.is_some()
                    || self.pending.contains(&true)
                    || self.jobs.as_ref().is_some_and(|jobs| !jobs.empty())
                {
                    return Err(Failure::Continuation);
                }
                self.halted = true;
            }
            _ if matches!(op, 0x20 | 0x21) => {
                let addr = common::address(c, w).ok_or(Failure::Authority)?;
                let rd = ((w >> 22) & 15) as usize;
                let val = c.registers[rd];
                if i == 0 {
                    if !(PORT..PORT + 4096).contains(&addr) || addr % 8 != 0 {
                        return Err(Failure::Authority);
                    }
                    let index = ((addr - PORT) / 8) as usize;
                    if op == 0x20 {
                        c.registers[rd] = self.page[index];
                    } else {
                        self.control(index, val)?;
                    }
                } else {
                    if addr != DATA || self.page[4] != i as u64 {
                        return Err(Failure::Authority);
                    }
                    let mem = self.memory.as_mut().ok_or(Failure::Authority)?;
                    if op == 0x20 {
                        c.registers[rd] =
                            u64::from_le_bytes(transfer(mem, 0, 8, None)?.try_into().unwrap());
                    } else {
                        transfer(mem, 0, 8, Some(&val.to_le_bytes()))?;
                    }
                }
                self.banks[i].pc += 4;
            }
            _ if matches!(op, 9 | 0x15 | 0x16 | 0x30) => common::execute(c, &self.text, &mut s)?,
            _ => return Err(Failure::Handler(w)),
        }
        if i != 0 {
            self.ticks += 1;
            if self.page[6] != 0 && self.ticks >= self.page[6] {
                self.capture(true);
            }
        }
        Ok(s)
    }
}

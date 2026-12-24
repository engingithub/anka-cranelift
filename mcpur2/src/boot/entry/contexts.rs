//! K4 scalar context banks. The guest writes timer reload, grant owner
//! and context selection. Hardware has no process state or syscall table.
use super::protected::transfer;
use super::*;
const PORT: u64 = 0x5000;
const DATA: u64 = 0x6000;
const TRAP: u32 = 0xe4000000;
const ERET: u32 = 0xe8000000;

pub struct Contexts {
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
        let text = Fabric::sealed_code(image).map_err(|_| Failure::Input)?;
        let banks = std::array::from_fn(|i| {
            let mut c = Cpu::new(limits[i], text.generation());
            c.registers[8] = input;
            c
        });
        let mut page = [0; 512];
        page[2] = reload;
        Ok(Self {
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
    pub fn pc(&self) -> u64 {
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
        self.page[offset..offset + 3].copy_from_slice(&self.banks[i].registers[..3]);
        self.pending[i] = true;
        self.slot = 0;
        self.banks[0].pc = 0;
        self.interrupts += timer as u64;
    }
    fn control(&mut self, index: usize, value: u64) -> Result<(), Failure> {
        match index {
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
                let j = self.selected.take().ok_or(Failure::Continuation)?;
                if !self.pending[j] {
                    return Err(Failure::Continuation);
                }
                self.pending[j] = false;
                self.slot = j;
                self.ticks = 0;
                let offset = 4 + 4 * j;
                self.banks[j].registers[..3].copy_from_slice(&self.page[offset..offset + 3]);
            }
            0xf8000000 if i == 0 => {
                if self.memory.is_some() || self.pending.contains(&true) {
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

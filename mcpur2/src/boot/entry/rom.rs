//! MCPUR2.07. The ROM names the reset and trap vectors, never the user
//! entry PC. A one-shot, supervisor-only MMIO device takes that decision
//! from guest ST instructions. This is an experimental board ABI.
use super::*;

pub const MAX_ROM: usize = 48 + 3 * Fabric::MAX_IMAGE;
const PORT: u64 = 0x9000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Boot(BootError),
    Fetch(Stop),
    Instruction(u32),
    Budget,
    Halted,
    Device,
    Stack,
    Entry,
}

#[derive(Default)]
struct Launch {
    sp: Option<u64>,
    service: Option<u8>,
    second: Option<u64>,
    ticks: Option<u64>,
}

impl Launch {
    // Only the reset supervisor owns this device. The commit write
    // consumes it, and no device handle is installed in the user bank.
    fn write(&mut self, addr: u64, value: u64) -> Result<Option<(u64, u64, u8)>, Error> {
        match addr.checked_sub(PORT) {
            Some(0) if self.sp.is_none() => {
                if value & 7 != 0 || !(0x1008..=0x2000).contains(&value) {
                    return Err(Error::Stack);
                }
                self.sp = Some(value);
            }
            Some(8) if self.service.is_none() => {
                self.service = Some(u8::try_from(value).map_err(|_| Error::Device)?);
            }
            Some(24) if self.second.is_none() => self.second = Some(value),
            Some(56) if value != 0 && self.ticks.is_none() => self.ticks = Some(value),
            Some(16) => {
                return Ok(Some((
                    value,
                    self.sp.ok_or(Error::Device)?,
                    self.service.ok_or(Error::Device)?,
                )))
            }
            _ => return Err(Error::Device),
        }
        Ok(None)
    }
}

pub struct Rom {
    pub(super) kernel: Supervisor,
    pub(super) text: Fabric,
    pub(super) peer: Option<Fabric>,
    pub(super) handoff: Option<handoff::Handoff>,
}

impl Rom {
    pub fn reset(bytes: &[u8]) -> Result<Self, Error> {
        let bad = Error::Boot(BootError::Image);
        if !(40..=MAX_ROM).contains(&bytes.len()) {
            return Err(bad);
        }
        let field = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let size = |i| {
            let n = usize::try_from(field(i)).map_err(|_| bad)?;
            if !(4..=Fabric::MAX_IMAGE).contains(&n) || n & 3 != 0 {
                return Err(bad);
            }
            Ok(n)
        };
        let k = size(8)?;
        let u = size(32)?;
        let (base, peer_size) = match &bytes[..8] {
            b"MCP2ROM1" => (40, 0),
            b"MCP2ROM2" if bytes.len() >= 48 => (48, size(40)?),
            _ => return Err(bad),
        };
        if base + k + u + peer_size != bytes.len() {
            return Err(bad);
        }
        let peer = if peer_size == 0 {
            None
        } else {
            Some(Fabric::sealed_code(&bytes[base + k + u..]).map_err(|_| bad)?)
        };
        let board = Board::provision(&bytes[base..base + k], 1).map_err(Error::Boot)?;
        let mut d = board.descriptor();
        d.reset_pc = field(16);
        d.trap_pc = field(24);
        let kernel = board.reset(d).map_err(Error::Boot)?;
        let mut text = Fabric::sealed_code(&bytes[base + k..base + k + u]).map_err(|_| bad)?;
        text.origin = 0x5000;
        Ok(Self {
            kernel,
            text,
            peer,
            handoff: None,
        })
    }

    pub fn enter(self, budget: usize) -> Result<(Vec<Trace>, Machine), Error> {
        self.enter_with_sink(budget, |_| true)
    }

    /// A sink refusal leaves the byte queued, including across launch.
    pub fn enter_with_sink(
        self,
        budget: usize,
        sink: impl FnMut(u8) -> bool,
    ) -> Result<(Vec<Trace>, Machine), Error> {
        let mut trace = Vec::new();
        let machine = self.enter_observed(budget, sink, |step| trace.push(step))?;
        Ok((trace, machine))
    }

    /// Report each retired instruction even if a later launch fails.
    /// Long polling loops need no unbounded trace buffer in the CLI.
    pub fn enter_observed(
        self,
        budget: usize,
        sink: impl FnMut(u8) -> bool,
        observe: impl FnMut(Trace),
    ) -> Result<Machine, Error> {
        self.enter_with_media(budget, None, sink, observe)
    }

    pub fn enter_with_media(
        self,
        budget: usize,
        media: Option<&mut dyn block::Media>,
        mut sink: impl FnMut(u8) -> bool,
        mut observe: impl FnMut(Trace),
    ) -> Result<Machine, Error> {
        let mut uart = uart::Uart::default();
        let Self {
            mut kernel,
            mut text,
            peer,
            mut handoff,
        } = self;
        if media.is_some() != handoff.as_ref().is_some_and(|h| h.archive.is_some()) {
            return Err(Error::Device);
        }
        let mut work = handoff
            .as_ref()
            .filter(|h| h.admission)
            .and_then(|h| h.archive.as_deref())
            .map(|a| admission::Workspace::new(a, kernel.bank.code.images[0].data.len() as u64));
        let mut disk = media.map(block::Controller::new);
        let mut device = Launch::default();
        for _ in 0..budget {
            if let Some(w) = &mut work {
                w.charge(kernel.cpu.pc)?;
            }
            let mut instruction = kernel
                .cpu
                .fetch(&mut kernel.bank.code)
                .map_err(Error::Fetch)?;
            let word = instruction.word;
            let mut store = None;
            let mut commit = None;
            match word >> 26 {
                0x17 | 0x1f | 0x20 | 0x21
                    if work.is_some()
                        && common::address(&kernel.cpu, word)
                            .is_some_and(|a| a >= admission::BASE) =>
                {
                    store = work
                        .as_mut()
                        .ok_or(Error::Device)?
                        .access(&mut kernel.cpu, &mut instruction)?;
                }
                _ if handoff.is_some() && handoff::Handoff::contains(&kernel.cpu, word) => {
                    store = handoff
                        .as_mut()
                        .ok_or(Error::Device)?
                        .access(&mut kernel.cpu, &mut instruction)
                        .map_err(|_| Error::Device)?;
                }
                _ if common::kernel_stack_op(&kernel.cpu, word) => {
                    store = common::memory_word(
                        &mut kernel.cpu,
                        &mut kernel.bank.stack,
                        STACK_BASE,
                        &mut instruction,
                    )
                    .map_err(|_| Error::Stack)?;
                }
                0x20 | 0x21 => {
                    let addr = common::address(&kernel.cpu, word).ok_or(Error::Device)?;
                    let rd = ((word >> 22) & 15) as usize;
                    if word >> 26 == 0x20 {
                        let value = if block::Controller::contains(addr) {
                            disk.as_mut().ok_or(Error::Device)?.read(addr)?
                        } else if addr == uart::READY {
                            uart.ready()
                        } else {
                            handoff.as_ref().ok_or(Error::Device)?.read(addr)?
                        };
                        kernel.cpu.registers[rd] = value;
                        instruction.write = Some((rd, value));
                    } else {
                        let value = kernel.cpu.registers[rd];
                        if addr == admission::SEAL {
                            if kernel.cpu.call_depth() != 0 {
                                return Err(Error::Device);
                            }
                            text = work.take().ok_or(Error::Device)?.seal(value)?;
                        } else if block::Controller::contains(addr) {
                            disk.as_mut().ok_or(Error::Device)?.write(addr, value)?;
                        } else if addr == uart::TX {
                            uart.send(value).ok_or(Error::Device)?;
                        } else if addr == grants::COMMAND {
                            handoff
                                .as_mut()
                                .and_then(|h| h.pool.as_mut())
                                .ok_or(Error::Device)?
                                .command(value, &text)?;
                        } else if addr == handoff::VECTOR {
                            handoff
                                .as_mut()
                                .ok_or(Error::Device)?
                                .install(&mut kernel, value)?;
                        } else {
                            if addr == PORT + 16 && kernel.cpu.call_depth() != 0 {
                                return Err(Error::Device);
                            }
                            if let Some(h) = &handoff {
                                h.check_write(&kernel, addr, value)?;
                            }
                            commit = device.write(addr, value)?;
                        }
                        store = Some((addr as usize, value));
                    }
                    kernel.cpu.pc += 4;
                }
                0x3e => return Err(Error::Halted),
                _ => common::execute(&mut kernel.cpu, &kernel.bank.code, &mut instruction)
                    .map_err(|_| Error::Instruction(word))?,
            }
            let retired = Trace {
                domain: kernel.descriptor.domain,
                instruction,
                store,
                after: if commit.is_some() {
                    Phase::User
                } else {
                    Phase::Reset
                },
            };
            if let Some((pc, sp, trap)) = commit {
                let offset = usize::try_from(pc).map_err(|_| Error::Entry)?;
                if pc & 3 != 0 {
                    return Err(Error::Entry);
                }
                if handoff.as_ref().is_some_and(|h| h.child.is_some()) && trap != 7 {
                    return Err(Error::Device);
                }
                let protected = handoff.as_mut().and_then(|h| h.pool.as_mut());
                let (text, stack) = if let Some(pool) = protected {
                    if sp != 0x2000 || device.second.is_some() {
                        return Err(Error::Stack);
                    }
                    pool.take()?
                } else {
                    (text, user_stack(0))
                };
                text.preflight(Port::Cpu, text.generation(), Access::Fetch, offset, 4)
                    .map_err(|_| Error::Entry)?;
                stack
                    .preflight(
                        Port::Cpu,
                        stack.generation(),
                        Access::Write,
                        (sp - 0x1008) as usize,
                        8,
                    )
                    .map_err(|_| Error::Stack)?;
                let mut user = Cpu::new(pc, text.generation());
                user.registers[SP] = sp;
                let policy = ReturnPolicy {
                    trap,
                    lanes: 1,
                    start_masked: false,
                };
                let mut machine = Machine::activate(kernel, text, Some(stack), user, policy)
                    .map_err(Error::Boot)?;
                machine.irq.remaining = device.ticks;
                if let Some(peer) = peer {
                    machine.install_peer(peer, device.second.ok_or(Error::Device)?)?;
                } else if let Some(entry) = device.second {
                    if sp <= 0x1800 {
                        return Err(Error::Stack);
                    }
                    if entry & 3 != 0 {
                        return Err(Error::Entry);
                    }
                    let offset = usize::try_from(entry).map_err(|_| Error::Entry)?;
                    machine
                        .text
                        .preflight(
                            Port::Cpu,
                            machine.text.generation(),
                            Access::Fetch,
                            offset,
                            4,
                        )
                        .map_err(|_| Error::Entry)?;
                    let mut cpu = Cpu::new(entry, machine.text.generation());
                    cpu.registers[SP] = 0x1800;
                    machine.irq.other = Some(interrupts::Suspended {
                        context: Machine::allocate_context().map_err(Error::Boot)?,
                        cpu,
                        enabled: true,
                    });
                }
                observe(retired);
                uart.drain(&mut sink);
                machine.uart = uart;
                machine.handoff = handoff;
                if machine.pool().is_some() {
                    machine.text.owner = Some(machine.context);
                    machine.stack.as_mut().ok_or(Error::Stack)?.owner = Some(machine.context);
                }
                return Ok(machine);
            }
            observe(retired);
            uart.drain(&mut sink);
        }
        Err(Error::Budget)
    }
}

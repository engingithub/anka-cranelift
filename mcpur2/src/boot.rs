//! Cold reset for one fixed-placement supervisor bank. Only the board
//! provisions resources. The descriptor selects existing bindings, never
//! creates authority from guest-provided addresses.
use crate::{
    cpu::{Cpu, Report},
    Fabric, Image,
};

pub mod entry;

pub const SP: usize = 15;
pub const STACK_BASE: u64 = 0x3000;
pub const STACK_TOP: u64 = STACK_BASE + Fabric::MAX_IMAGE as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub object: u64,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub version: u32,
    pub incarnation: u64,
    pub domain: u64,
    pub map: u64,
    pub agent: u64,
    pub code: Binding,
    pub stack: Binding,
    pub reset_pc: u64,
    pub trap_pc: u64,
    pub sp: u64,
    pub event_slots: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootError {
    ResultPolicy,
    Image,
    Identity,
    Code,
    Stack,
    ResetPc,
    TrapPc,
    StackPointer,
    EventStorage,
}

/// Private storage cannot be borrowed by a guest or passed to another
/// Fabric. The slot holds the scalar caller image during entry.
struct Bank {
    incarnation: u64,
    code: Fabric,
    stack: Fabric,
    slot: Option<Cpu>,
}

pub struct Board(Bank);

impl Board {
    /// Trusted cold-boot input. Firmware supplies a fresh incarnation.
    pub fn provision(image: &[u8], incarnation: u64) -> Result<Self, BootError> {
        if incarnation == 0 {
            return Err(BootError::Identity);
        }
        if image.len() & 3 != 0 {
            return Err(BootError::Image);
        }
        let code = Fabric::sealed_code(image).map_err(|_| BootError::Image)?;
        Ok(Self::with_code(code, incarnation))
    }

    fn with_code(code: Fabric, incarnation: u64) -> Self {
        // The stack is a distinct RW/NX object, never a migration marker.
        let mut stack = Fabric::new(Fabric::MAX_IMAGE, false);
        stack.origin = STACK_BASE as usize;
        stack.images = std::array::from_fn(|_| Image::clean(Fabric::MAX_IMAGE));
        stack.images[0].initialized.fill(true);
        Self(Bank {
            incarnation,
            code,
            stack,
            slot: None,
        })
    }

    pub fn descriptor(&self) -> Descriptor {
        Descriptor {
            version: 1,
            incarnation: self.0.incarnation,
            domain: 1,
            map: 1,
            agent: 1,
            code: Binding {
                object: 1,
                generation: self.0.code.generation(),
            },
            stack: Binding {
                object: 2,
                generation: self.0.stack.generation(),
            },
            reset_pc: 0,
            trap_pc: 0,
            sp: STACK_TOP,
            event_slots: 1,
        }
    }

    /// Consuming the board prevents a second live owner. All validation
    /// precedes publication. Failure yields neither a CPU nor a user path.
    pub fn reset(self, d: Descriptor) -> Result<Supervisor, BootError> {
        let trusted = self.descriptor();
        let bank = self.0;
        if (d.version, d.incarnation, d.domain, d.map, d.agent)
            != (
                trusted.version,
                trusted.incarnation,
                trusted.domain,
                trusted.map,
                trusted.agent,
            )
        {
            return Err(BootError::Identity);
        }
        if d.code != trusted.code || !bank.code.live() || !bank.code.sealed {
            return Err(BootError::Code);
        }
        if d.stack != trusted.stack || !bank.stack.live() || bank.stack.sealed {
            return Err(BootError::Stack);
        }
        let fits = |pc: u64| {
            pc & 3 == 0
                && pc
                    .checked_add(4)
                    .is_some_and(|end| end <= bank.code.images[0].data.len() as u64)
        };
        if !fits(d.reset_pc) {
            return Err(BootError::ResetPc);
        }
        if !fits(d.trap_pc) {
            return Err(BootError::TrapPc);
        }
        // A descending stack needs room for the first full word at SP-8.
        if d.sp & 7 != 0 || !(STACK_BASE + 8..=STACK_TOP).contains(&d.sp) {
            return Err(BootError::StackPointer);
        }
        if d.event_slots != 1 || bank.slot.is_some() {
            return Err(BootError::EventStorage);
        }
        let mut cpu = Cpu::new(d.reset_pc, d.code.generation);
        cpu.registers[SP] = d.sp;
        Ok(Supervisor {
            cpu,
            bank,
            descriptor: d,
            interrupts_enabled: false,
        })
    }
}

/// The type fixes privilege and map selection for the entire reset run.
/// There is no external CPU, stack or map argument to substitute at fetch.
pub struct Supervisor {
    cpu: Cpu,
    bank: Bank,
    descriptor: Descriptor,
    interrupts_enabled: bool,
}

impl Supervisor {
    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }
    pub fn descriptor(&self) -> Descriptor {
        self.descriptor
    }
    pub fn interrupts_enabled(&self) -> bool {
        self.interrupts_enabled
    }
    pub fn run(&mut self, budget: usize) -> Report {
        self.cpu.run(&mut self.bank.code, budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cpu::{Flags, Stop, SMOKE},
        Access, Fault, Port,
    };
    fn board() -> Board {
        Board::provision(&SMOKE, 7).unwrap()
    }

    #[test]
    fn cold_reset_and_first_fetch() {
        let b = board();
        let mut d = b.descriptor();
        d.reset_pc = 4;
        d.trap_pc = 8;
        d.sp = STACK_BASE + 8;
        let mut m = b.reset(d).unwrap();
        let mut regs = [0; 16];
        regs[SP] = d.sp;
        assert_eq!(m.cpu().registers, regs);
        assert_eq!(m.cpu().flags, Flags::default());
        assert_eq!(m.cpu().pc, 4);
        assert_eq!(m.descriptor(), d);
        assert!(!m.interrupts_enabled());
        assert!(m.bank.slot.is_none());
        assert!(m.run(0).steps.is_empty());
        let r = m.run(2);
        assert_eq!(r.stop, Stop::Halted);
        assert_eq!(r.steps[0].address, 0x1004);
        assert_eq!(m.cpu().registers[0], 2);
        assert_eq!(m.cpu().pc, 8);
    }

    #[test]
    fn stack_and_text_are_independent() {
        let b = board();
        let d = b.descriptor();
        let mut m = b.reset(d).unwrap();
        let sp = m.cpu().registers[SP];
        let code = &mut m.bank.code;
        let stack = &mut m.bank.stack;
        assert_eq!(code.base(), 0x1000);
        assert_eq!(stack.base(), 0x3000);
        assert!(stack.images()[0].data.iter().all(|b| *b == 0));
        assert!(stack.images()[0].tags.iter().all(|t| !t));
        assert!(stack.images()[0].initialized.iter().all(|i| *i));
        assert_eq!(
            code.issue(Port::Cpu, d.code.generation, Access::Write, 0, 4),
            Err(Fault::Denied)
        );
        assert_eq!(
            stack.issue(Port::Cpu, d.stack.generation, Access::Fetch, 0, 4),
            Err(Fault::Denied)
        );
        let offset = (sp - 8 - STACK_BASE) as usize;
        let t = stack
            .issue(Port::Cpu, d.stack.generation, Access::Write, offset, 8)
            .unwrap();
        assert_eq!(stack.prepare(t).unwrap(), 0x3ff8);
        stack.finish(t, Some(&[0xab; 8])).unwrap();
        assert_eq!(&stack.images()[0].data[offset..], &[0xab; 8]);
        assert_eq!(code.images()[0].data, SMOKE);
        assert_eq!(m.run(3).stop, Stop::Halted);
        assert_eq!(m.cpu().registers[0], 42);
    }

    #[test]
    fn reject_incomplete_boot_images() {
        for len in [0, 1, 3, 5, 4097, 4100] {
            assert!(matches!(
                Board::provision(&vec![0; len], 7),
                Err(BootError::Image)
            ));
        }
        assert!(matches!(
            Board::provision(&SMOKE, 0),
            Err(BootError::Identity)
        ));
        let b = Board::provision(&[0; 4096], 1).unwrap();
        let mut d = b.descriptor();
        d.trap_pc = 4092;
        assert!(b.reset(d).is_ok());
    }

    #[test]
    fn reject_descriptor_substitution() {
        use BootError::*;
        let d = board().descriptor();
        let reject = |bad, reason| assert_eq!(board().reset(bad).err(), Some(reason));
        reject(Descriptor { version: 2, ..d }, Identity);
        reject(Board::provision(&SMOKE, 6).unwrap().descriptor(), Identity);
        reject(Descriptor { map: 9, ..d }, Identity);
        reject(Descriptor { domain: 9, ..d }, Identity);
        reject(Descriptor { agent: 9, ..d }, Identity);
        reject(Descriptor { code: d.stack, ..d }, Code);
        reject(Descriptor { stack: d.code, ..d }, Stack);
        reject(
            Descriptor {
                code: Binding {
                    generation: 2,
                    ..d.code
                },
                ..d
            },
            Code,
        );
        reject(
            Descriptor {
                stack: Binding {
                    generation: 2,
                    ..d.stack
                },
                ..d
            },
            Stack,
        );
        for addr in [2, 12, u64::MAX - 3, STACK_BASE] {
            reject(
                Descriptor {
                    reset_pc: addr,
                    ..d
                },
                ResetPc,
            );
            reject(Descriptor { trap_pc: addr, ..d }, TrapPc);
        }
        for sp in [0, STACK_BASE, STACK_BASE + 9, STACK_TOP + 8, u64::MAX] {
            reject(Descriptor { sp, ..d }, StackPointer);
        }
        for event_slots in [0, 2] {
            reject(Descriptor { event_slots, ..d }, EventStorage);
        }
    }

    #[test]
    fn reject_unavailable_resources() {
        let d = board().descriptor();
        let mut b = board();
        b.0.code.revoke();
        assert_eq!(b.reset(d).err(), Some(BootError::Code));
        let mut b = board();
        b.0.stack.revoke();
        assert_eq!(b.reset(d).err(), Some(BootError::Stack));
        let mut b = board();
        b.0.code.sealed = false;
        assert_eq!(b.reset(d).err(), Some(BootError::Code));
        let mut b = board();
        b.0.stack.sealed = true;
        assert_eq!(b.reset(d).err(), Some(BootError::Stack));
        let mut b = board();
        b.0.slot = Some(Cpu::new(0, 1));
        assert_eq!(b.reset(d).err(), Some(BootError::EventStorage));
    }
}

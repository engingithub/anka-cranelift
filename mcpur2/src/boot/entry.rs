//! Single-event SH03 machine. A host may provision a fixture and observe
//! transitions, but cannot supply an instruction, bank or return PC at entry.
mod admission;
pub mod block;
mod common;
pub mod contexts;
pub mod resources;
mod grants;
mod handoff;
pub use handoff::DevelopmentBoard;
mod eret;
mod interrupts;
mod process;
pub(crate) mod protected;
pub use protected::at08;
pub use protected::linked::Linked;
pub use protected::replay::Replay;
pub use protected::linked::supervisor::Service;
mod uart;
pub use interrupts::Cause;
use interrupts::Interrupts;
pub use uart::Rx;
pub mod rom;
use super::{Board, BootError, Descriptor, Supervisor, SP, STACK_BASE};
use crate::{
    cpu::{Cpu, Flags, Step, Stop},
    Access, Fabric, Gate, Port,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Input,
    User(Stop),
    Stopped,
    Authority,
    Destination,
    Publication,
    NoSlot,
    Exhausted,
    Continuation,
    Capture,
    Invalid,
    Changed,
    Fetch(Stop),
    Data,
    Overflow,
    Handler(u32),
    Stack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Reset,
    User,
    Vector,
    Service,
    Halted,
    Quarantine(Failure),
}

/// User bindings in the current boot incarnation. The map and both
/// backing objects remain private and live for the duration of this event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub handler: Descriptor,
    pub event: u64,
    pub context: u64,
    pub user_domain: u64,
    pub user_map: u64,
    pub code_generation: u64,
    pub stack_generation: Option<u64>,
    pub interrupts_enabled: bool,
    pub cause: Cause,
    pub return_pc: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trace {
    /// Authority issuing this instruction, before any mode change.
    pub domain: u64,
    pub instruction: Step,
    pub after: Phase,
    pub store: Option<(usize, u64)>,
}

/// Trusted per-launch policy. Only scalar writes made by this service
/// may cross ERET. No result export is the default.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReturnPolicy {
    pub trap: u8,
    pub lanes: u16,
    pub start_masked: bool,
}

pub struct Machine {
    handoff: Option<handoff::Handoff>,
    uart: uart::Uart,
    pair: Option<process::Pair>,
    context: u64,
    policy: ReturnPolicy,
    user_interrupts: bool,
    written: u16,
    protected: Option<Header>,
    kernel: Supervisor,
    user: Cpu,
    text: Fabric,
    stack: Option<Fabric>,
    phase: Phase,
    header: Option<Header>,
    last_event: u64,
    irq: Interrupts,
    #[cfg(test)]
    injection: Option<Failure>,
}

impl Board {
    /// Trusted test launcher until guest boot. User SP is ordinary register
    /// data and may even refer to an unmapped stack.
    pub fn launch(
        self,
        d: Descriptor,
        image: &[u8],
        registers: [u64; 16],
        flags: Flags,
        mapped: bool,
    ) -> Result<Machine, BootError> {
        self.launch_with_policy(d, image, registers, flags, mapped, ReturnPolicy::default())
    }

    pub fn launch_with_policy(
        self,
        d: Descriptor,
        image: &[u8],
        registers: [u64; 16],
        flags: Flags,
        mapped: bool,
        policy: ReturnPolicy,
    ) -> Result<Machine, BootError> {
        if policy.lanes & !0x1fff != 0 {
            return Err(BootError::ResultPolicy);
        }
        let kernel = self.reset(d)?;
        let mut text = Fabric::sealed_code(image).map_err(|_| BootError::Image)?;
        text.origin = 0x5000;
        let mut user = Cpu::new(0, text.generation());
        user.registers = registers;
        user.flags = flags;
        // Distinct backing even if the user and kernel use the same virtual SP.
        let stack = mapped.then(|| user_stack(0xa5));
        Machine::activate(kernel, text, stack, user, policy)
    }
}

fn user_stack(fill: u8) -> Fabric {
    let mut data = Fabric::new(Fabric::MAX_IMAGE, false);
    data.origin = 0x7000;
    data.images = std::array::from_fn(|_| crate::Image::clean(Fabric::MAX_IMAGE));
    data.images[0].store(0..Fabric::MAX_IMAGE, &[fill; Fabric::MAX_IMAGE]);
    data
}

impl Machine {
    fn allocate_context() -> Result<u64, BootError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        // Distinct live fixtures may share every numeric board ID. Never
        // recycle a context while another event could name it.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| BootError::Identity)
    }
    fn activate(
        kernel: Supervisor,
        text: Fabric,
        stack: Option<Fabric>,
        user: Cpu,
        policy: ReturnPolicy,
    ) -> Result<Self, BootError> {
        let context = Self::allocate_context()?;
        Ok(Machine {
            handoff: None,
            pair: None,
            uart: uart::Uart::default(),
            context,
            policy,
            user_interrupts: !policy.start_masked,
            written: 0,
            protected: None,
            kernel,
            user,
            text,
            stack,
            phase: Phase::User,
            header: None,
            last_event: 0,
            irq: Interrupts::default(),
            #[cfg(test)]
            injection: None,
        })
    }
}

fn ready(f: &Fabric) -> bool {
    f.live() && f.gate == Gate::Open && f.side == 0 && f.pins.iter().all(Option::is_none)
}

impl Machine {
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn post_timer(&mut self) {
        self.irq.timer = true;
    }
    pub fn timer_pending(&self) -> bool {
        self.irq.timer
    }
    pub fn saved(&self) -> Option<(Header, &Cpu)> {
        Some((self.header?, self.kernel.bank.slot.as_ref()?))
    }
    pub fn active(&self) -> Option<(&Cpu, bool)> {
        match self.phase {
            Phase::User => Some((&self.user, self.user_interrupts)),
            Phase::Vector | Phase::Service => {
                Some((&self.kernel.cpu, self.kernel.interrupts_enabled))
            }
            _ => None,
        }
    }
    pub fn kernel_stack(&self) -> &[u8] {
        &self.kernel.bank.stack.images()[0].data
    }
    pub fn user_stack(&self) -> Option<&[u8]> {
        self.stack.as_ref().map(|s| s.images()[0].data.as_slice())
    }

    /// Exactly one instruction per call. Terminal states cannot retry,
    /// resume the caller or issue a second memory transaction.
    pub fn step(&mut self) -> Result<Trace, Failure> {
        self.step_with_rx(|| Rx::Pending)
    }

    /// The device can obtain at most one byte. Ordinary instructions and
    /// failed authentication never poll the transport.
    pub fn step_with_rx(&mut self, source: impl FnOnce() -> Rx) -> Result<Trace, Failure> {
        let ticking = self.irq.remaining.is_some();
        let result = match self.phase {
            Phase::User => self.user_step(),
            Phase::Vector => self.first_store(),
            Phase::Quarantine(reason) => return Err(reason),
            Phase::Service => self.service_step(source),
            Phase::Reset | Phase::Halted => return Err(Failure::Stopped),
        };
        if let Err(reason) = result {
            self.phase = Phase::Quarantine(reason);
        } else if ticking {
            self.irq.tick();
        }
        result
    }

    fn user_step(&mut self) -> Result<Trace, Failure> {
        self.verify_active()?;
        let mut instruction = self.user.fetch(&mut self.text).map_err(Failure::User)?;
        if self.child().is_some() && self.irq.secondary {
            return self.child_step(instruction);
        }
        if self.pool().is_some() {
            return self.protected_step(instruction);
        }
        if matches!(instruction.word >> 26, 0x20 | 0x21) {
            if self.pair.is_none()
                && !common::address(&self.user, instruction.word)
                    .is_some_and(|a| (0x1000..0x2000).contains(&a))
            {
                return Err(Failure::User(Stop::UnsupportedInstruction(
                    instruction.word,
                )));
            }
            // ROM1's two-context timer fixture shares a bank. Honor the
            // same half-stack boundary as the ERET destination checks.
            if self.pair.is_none() && self.irq.other.is_some() {
                let a = common::address(&self.user, instruction.word).ok_or(Failure::Stack)?;
                if (a < 0x1800) != self.irq.secondary {
                    return Err(Failure::Stack);
                }
            }
            let store = common::memory_word(
                &mut self.user,
                self.stack.as_mut().ok_or(Failure::Stack)?,
                0x1000,
                &mut instruction,
            )?;
            return Ok(Trace {
                domain: self.user_domain(),
                instruction,
                after: self.phase,
                store,
            });
        }
        if instruction.word >> 26 == 0x3a {
            return Err(Failure::Authority);
        }
        if instruction.word >> 26 == 0x39 {
            self.enter(Cause::Trap(instruction.word as u8))?;
        } else if instruction.word >> 26 == 0x3e {
            instruction = self.user.scalar(instruction).map_err(Failure::User)?;
            self.phase = Phase::Halted;
        } else {
            common::execute(&mut self.user, &self.text, &mut instruction).map_err(|e| match e {
                Failure::Handler(w) => Failure::User(Stop::UnsupportedInstruction(w)),
                other => other,
            })?;
        }
        Ok(Trace {
            domain: self.user_domain(),
            instruction,
            after: self.phase,
            store: None,
        })
    }

    fn valid(&self, h: Header) -> bool {
        let bank = &self.kernel.bank;
        let d = h.handler;
        self.verify_active().is_ok()
            && d == self.kernel.descriptor
            && d.incarnation == bank.incarnation
            && ready(&bank.code)
            && bank.code.sealed
            && bank.code.generation() == d.code.generation
            && ready(&bank.stack)
            && !bank.stack.sealed
            && bank.stack.generation() == d.stack.generation
            && ready(&self.text)
            && self.text.generation() == h.code_generation
            && self.stack.as_ref().is_none_or(ready)
            && self.stack.as_ref().map(Fabric::generation) == h.stack_generation
            && bank.slot.as_ref() == Some(&self.user)
            && self.header == Some(h)
            && h.event == self.last_event
    }

    fn enter(&mut self, cause: Cause) -> Result<(), Failure> {
        // Exclusive borrow freezes both banks. No callback can observe
        // private staging. A busy slot and its prior owner are untouched.
        if self.kernel.bank.slot.is_some() {
            return Err(Failure::NoSlot);
        }
        let event = self.last_event.checked_add(1).ok_or(Failure::Exhausted)?;
        let return_pc = match cause {
            Cause::Trap(_) => self.user.pc.checked_add(4).ok_or(Failure::Continuation)?,
            Cause::Illegal | Cause::Timer | Cause::Device => self.user.pc,
        };
        self.last_event = event;
        let d = self.kernel.descriptor;
        let h = Header {
            handler: d,
            event,
            context: self.context,
            user_domain: self.user_domain(),
            user_map: self.user_domain(),
            code_generation: self.text.generation(),
            stack_generation: self.stack.as_ref().map(Fabric::generation),
            interrupts_enabled: self.user_interrupts,
            cause,
            return_pc,
        };
        // Whole-value capture has no partially visible representation.
        #[cfg(test)]
        if self.injection == Some(Failure::Capture) {
            return Err(Failure::Capture);
        }
        self.kernel.bank.slot = Some(self.user.clone());
        self.header = Some(h);
        self.protected = Some(h);
        self.written = 0;
        if !self.valid(h) {
            return Err(Failure::Invalid);
        }
        let mut handler = Cpu::new(d.trap_pc, d.code.generation);
        handler.registers[SP] = d.sp;
        #[cfg(test)]
        if self.injection == Some(Failure::Changed) {
            self.kernel.bank.stack.revoke();
        }
        if !self.valid(h) {
            return Err(Failure::Changed);
        }
        self.kernel.cpu = handler;
        self.kernel.interrupts_enabled = false;
        self.phase = Phase::Vector;
        Ok(())
    }

    fn first_store(&mut self) -> Result<Trace, Failure> {
        let k = &mut self.kernel;
        let instruction = k.cpu.fetch(&mut k.bank.code).map_err(Failure::Fetch)?;
        let word = instruction.word;
        // This bounded entry profile requires an actual ST based on SP.
        // Unsupported handlers cannot silently qualify as service reached.
        if word >> 26 != 0x21 || ((word >> 18) & 15) as usize != SP {
            return Err(Failure::Handler(word));
        }
        let source = ((word >> 22) & 15) as usize;
        let value = k.cpu.registers[source];
        let displacement = (((word << 14) as i32) >> 14) as i64;
        let addr = k.cpu.registers[SP]
            .checked_add_signed(displacement)
            .ok_or(Failure::Stack)?;
        if addr & 7 != 0 {
            return Err(Failure::Stack);
        }
        let offset = usize::try_from(addr.checked_sub(STACK_BASE).ok_or(Failure::Stack)?)
            .map_err(|_| Failure::Stack)?;
        let stack = &mut k.bank.stack;
        let t = stack
            .issue(
                Port::Cpu,
                k.descriptor.stack.generation,
                Access::Write,
                offset,
                8,
            )
            .map_err(|_| Failure::Stack)?;
        let physical = stack.prepare(t).map_err(|_| Failure::Stack)?;
        stack
            .finish(t, Some(&value.to_le_bytes()))
            .map_err(|_| Failure::Stack)?;
        k.cpu.pc += 4;
        self.phase = Phase::Service;
        Ok(Trace {
            domain: k.descriptor.domain,
            instruction,
            after: self.phase,
            store: Some((physical, value)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{boot::STACK_TOP, Fault};

    const HALT: u32 = 0xf8000000;
    const TRAP: u32 = 0xe400002a;
    const ST_SP: u32 = 0x87fffff8; // st sp,sp,-8
    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    fn fixture(handler: u32, mapped: bool) -> Machine {
        let b = Board::provision(&bytes(&[HALT, handler, HALT]), 9).unwrap();
        let mut d = b.descriptor();
        d.trap_pc = 4;
        let mut regs = std::array::from_fn(|i| u64::MAX - i as u64);
        regs[SP] = if mapped { STACK_TOP } else { u64::MAX };
        b.launch(
            d,
            &bytes(&[TRAP, HALT]),
            regs,
            Flags {
                z: false,
                n: true,
                c: true,
                v: true,
            },
            mapped,
        )
        .unwrap()
    }

    #[test]
    fn switch_and_store_are_isolated() {
        for mapped in [true, false] {
            let mut m = fixture(ST_SP, mapped);
            let before = m.user.clone();
            let user_stack = m.stack.clone();
            assert_eq!(m.active(), Some((&before, true)));
            let trap = m.step().unwrap();
            assert_eq!(
                (trap.instruction.address, trap.after),
                (0x5000, Phase::Vector)
            );
            let (h, saved) = m.saved().unwrap();
            assert_eq!(saved, &before);
            assert_eq!(
                (
                    h.event,
                    h.cause.code(),
                    h.return_pc,
                    h.user_domain,
                    h.user_map
                ),
                (1, 42, 4, 2, 2)
            );
            assert!(h.interrupts_enabled);
            assert_eq!(h.handler.incarnation, 9);
            assert_eq!(h.stack_generation, mapped.then_some(1));
            let mut expected = Cpu::new(4, 1);
            expected.registers[SP] = STACK_TOP;
            assert_eq!(m.active(), Some((&expected, false)));
            assert!(m.kernel_stack().iter().all(|b| *b == 0));
            m.post_timer();
            let st = m.step().unwrap();
            assert_eq!((st.instruction.address, st.after), (0x1004, Phase::Service));
            assert_eq!(st.store, Some((0x3ff8, STACK_TOP)));
            assert_eq!(&m.kernel_stack()[4088..], &STACK_TOP.to_le_bytes());
            assert!(m.kernel_stack()[..4088].iter().all(|b| *b == 0));
            assert_eq!(m.stack, user_stack);
            assert_eq!(m.saved(), Some((h, &before)));
            expected.pc = 8;
            assert_eq!(m.active(), Some((&expected, false)));
            assert!(m.timer_pending());
            assert_eq!(m.step().unwrap().after, Phase::Halted);
            assert_eq!(m.step(), Err(Failure::Stopped));
            assert!(ready(&m.kernel.bank.stack));
        }
    }

    #[test]
    fn user_sequence_saves_issuing_pc_and_actual_store_operands() {
        // An ADDI before TRAP changes both R0 and flags. The handler
        // stores clean R0 at a different displacement.
        let mut m = fixture(0x843ffff0, true);
        let mut code = Fabric::sealed_code(&bytes(&[0x40000001, TRAP, HALT])).unwrap();
        code.origin = 0x5000;
        m.text = code;
        assert_eq!(m.step().unwrap().after, Phase::User);
        let caller = m.user.clone();
        assert!(caller.flags.z && caller.flags.c);
        m.step().unwrap();
        let (h, saved) = m.saved().unwrap();
        assert_eq!(saved, &caller);
        assert_eq!((saved.pc, h.return_pc), (4, 8));
        assert_eq!(m.step().unwrap().store, Some((0x3ff0, 0)));
    }

    fn blocked(m: &mut Machine, why: Failure) {
        let k = m.kernel.bank.stack.images().clone();
        let u = m.stack.clone();
        assert_eq!(m.step(), Err(why));
        assert_eq!(m.phase(), Phase::Quarantine(why));
        assert!(m.active().is_none());
        let code = m.kernel.bank.code.clone();
        let data = m.kernel.bank.stack.clone();
        let text = m.text.clone();
        assert_eq!(m.step(), Err(why));
        assert_eq!(m.kernel.bank.stack.images(), &k);
        assert_eq!(m.kernel.bank.stack, data);
        assert_eq!(m.kernel.bank.code, code);
        assert_eq!(m.text, text);
        assert_eq!(m.stack, u);
    }

    #[test]
    fn no_slot_exhaustion_and_capture_failure() {
        let mut m = fixture(ST_SP, true);
        let old = Cpu::new(88, 9);
        m.kernel.bank.slot = Some(old.clone());
        blocked(&mut m, Failure::NoSlot);
        assert_eq!(m.kernel.bank.slot, Some(old));
        assert_eq!(m.last_event, 0);
        let mut m = fixture(ST_SP, true);
        m.last_event = u64::MAX;
        blocked(&mut m, Failure::Exhausted);
        assert!(m.saved().is_none());
        let mut m = fixture(ST_SP, true);
        m.injection = Some(Failure::Capture);
        blocked(&mut m, Failure::Capture);
        assert!(m.kernel.bank.slot.is_none() && m.header.is_none());
    }

    #[test]
    fn invalid_and_changed_banks_do_not_publish() {
        for changed in [false, true] {
            let mut m = fixture(ST_SP, true);
            let before = m.user.clone();
            if changed {
                m.injection = Some(Failure::Changed);
            } else {
                m.kernel.bank.code.revoke();
            }
            blocked(
                &mut m,
                if changed {
                    Failure::Changed
                } else {
                    Failure::Invalid
                },
            );
            assert_eq!(m.saved().unwrap().1, &before);
            assert_eq!(m.kernel.cpu.pc, 0);
        }
        let mut m = fixture(ST_SP, true);
        m.kernel
            .bank
            .stack
            .issue(Port::Dma, 1, Access::Read, 0, 8)
            .unwrap();
        blocked(&mut m, Failure::Invalid);
        assert!(m.kernel.bank.stack.ticket(Port::Dma).is_some());
    }

    #[test]
    fn late_faults_quarantine_saved_caller() {
        for fetch in [true, false] {
            let mut m = fixture(ST_SP, true);
            m.step().unwrap();
            m.post_timer();
            let before = m.user.clone();
            if fetch {
                m.kernel.bank.code.revoke();
                blocked(&mut m, Failure::Fetch(Stop::FetchFault(Fault::Stale)));
            } else {
                m.kernel.bank.stack.revoke();
                blocked(&mut m, Failure::Stack);
            }
            assert_eq!(m.saved().unwrap().1, &before);
            assert_eq!(m.kernel.cpu.pc, 4);
            assert!(m.timer_pending());
        }
    }

    #[test]
    fn bad_handler_and_stack_addresses_never_commit() {
        for word in [HALT, TRAP, 0x84000000, 0x87ffffff, 0x87fc0000, 0x87fe0000] {
            let mut m = fixture(word, true);
            m.step().unwrap();
            let why = if matches!(word, HALT | TRAP | 0x84000000) {
                Failure::Handler(word)
            } else {
                Failure::Stack
            };
            blocked(&mut m, why);
            assert!(m.saved().is_some());
        }
    }
}

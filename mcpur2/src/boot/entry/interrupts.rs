//! A clock and a pending latch belong to the machine, never to the
//! context that happens to be running when the interrupt arrives.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Trap(u8),
    Timer,
    Device,
    Illegal,
}
impl Cause {
    pub fn code(self) -> u64 {
        match self {
            Self::Trap(n) => n.into(),
            Self::Timer => 256,
            Self::Device => 257,
            Self::Illegal => 258,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Suspended {
    pub context: u64,
    pub cpu: Cpu,
    pub enabled: bool,
}

#[derive(Default)]
pub(super) struct Interrupts {
    pub timer: bool,
    device: bool,
    device_turn: bool,
    pub remaining: Option<u64>,
    pub other: Option<Suspended>,
    pub secondary: bool,
    pub switch: bool,
}

impl Interrupts {
    pub fn tick(&mut self) {
        if let Some(n) = self.remaining {
            self.remaining = n.checked_sub(1).filter(|&n| n != 0);
            if self.remaining.is_none() {
                self.timer = true;
            }
        }
    }
}

impl Machine {
    pub fn post_device(&mut self) {
        self.irq.device = true;
    }
    pub fn device_pending(&self) -> bool {
        self.irq.device
    }
    pub fn context_id(&self) -> u64 {
        self.context
    }
    pub fn context_slot(&self) -> u8 {
        self.irq.secondary as u8
    }

    /// Sample once before fetch. Only a published handler owns the
    /// selected event. Failed entry leaves both latches and turn intact.
    pub fn deliver_pending(&mut self) -> Result<Option<Cause>, Failure> {
        if self.phase != Phase::User || !self.user_interrupts {
            return Ok(None);
        }
        let tied = self.irq.timer && self.irq.device;
        let cause = match (self.irq.timer, self.irq.device) {
            (false, false) => return Ok(None),
            (false, true) => Cause::Device,
            (true, true) if self.irq.device_turn => Cause::Device,
            _ => Cause::Timer,
        };
        if let Err(e) = self.enter(cause) {
            self.phase = Phase::Quarantine(e);
            return Err(e);
        }
        if cause == Cause::Timer {
            self.irq.timer = false;
        } else {
            self.irq.device = false;
        }
        if tied {
            self.irq.device_turn = !self.irq.device_turn;
        }
        Ok(Some(cause))
    }

    // ST 1 to 0x9030 requests the other context. Only a validated
    // timer ERET commits the exchange; the live handler never changes.
    pub(super) fn interrupt_store(&mut self, step: Step) -> Result<Trace, Failure> {
        let h = self.header.ok_or(Failure::Authority)?;
        self.authenticate(h)?;
        let word = step.word;
        let value = self.kernel.cpu.registers[((word >> 22) & 15) as usize];
        let base = self.kernel.cpu.registers[((word >> 18) & 15) as usize];
        let disp = (((word << 14) as i32) >> 14) as i64;
        let addr = base.checked_add_signed(disp).ok_or(Failure::Authority)?;
        match addr {
            process::CONTROL if self.child().is_some() => self.process_command(h.cause, value)?,
            0x9038
                if self.child().is_some()
                    && !self.irq.secondary
                    && h.cause == Cause::Trap(self.policy.trap)
                    && value != 0
                    && self.irq.remaining.is_none() =>
            {
                self.irq.remaining = Some(value)
            }
            grants::COMMAND if self.child().is_none() => self.revoke_map(value)?,
            uart::TX => self.uart.send(value).ok_or(Failure::Authority)?,
            _ if h.cause != Cause::Timer => return Err(Failure::Authority),
            0x9030
                if self.child().is_none()
                    && value == 1
                    && self.irq.other.is_some()
                    && !self.irq.switch =>
            {
                self.irq.switch = true
            }
            0x9038 if value != 0 && self.irq.remaining.is_none() => {
                self.irq.remaining = Some(value)
            }
            _ => return Err(Failure::Authority),
        }
        self.kernel.cpu.pc += 4;
        Ok(Trace {
            domain: h.handler.domain,
            instruction: step,
            after: self.phase,
            store: Some((addr as usize, value)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ST: u32 = 0x87fffff8;
    const ERET: u32 = 0xe8000000;
    const HALT: u32 = 0xf8000000;
    const TRAP: u32 = 0xe4000000;
    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn fixture(handler: &[u32], masked: bool) -> Machine {
        let board = Board::provision(&bytes(handler), 1).unwrap();
        let d = board.descriptor();
        let mut regs = [0; 16];
        regs[SP] = 0x2000;
        regs[0] = 80;
        let policy = ReturnPolicy {
            trap: 0,
            lanes: 1,
            start_masked: masked,
        };
        board
            .launch_with_policy(
                d,
                &bytes(&[TRAP, HALT]),
                regs,
                Flags {
                    c: true,
                    ..Flags::default()
                },
                true,
                policy,
            )
            .unwrap()
    }

    #[test]
    fn interrupt_retries_pc_and_never_exports_scratch() {
        for cause in [Cause::Timer, Cause::Device] {
            let mut m = fixture(&[ST, 0x58000063, ERET], false);
            let caller = m.user.clone();
            if cause == Cause::Timer {
                m.post_timer()
            } else {
                m.post_device()
            }
            assert_eq!(m.deliver_pending(), Ok(Some(cause)));
            let (h, saved) = m.saved().unwrap();
            assert_eq!(saved, &caller);
            assert_eq!((h.cause, h.return_pc), (cause, 0));
            for _ in 0..3 {
                m.step().unwrap();
            }
            assert_eq!(m.active(), Some((&caller, true)));
            assert_eq!(m.step().unwrap().instruction.pc, 0);
            let (h, _) = m.saved().unwrap();
            assert_eq!((h.cause, h.return_pc), (Cause::Trap(0), 4));
        }
    }

    #[test]
    fn tie_rotation_and_masked_arrivals() {
        let mut m = fixture(&[ST, ERET], false);
        m.post_timer();
        m.post_timer();
        m.post_device();
        for winner in [Cause::Timer, Cause::Device, Cause::Timer, Cause::Device] {
            assert_eq!(m.deliver_pending(), Ok(Some(winner)));
            assert_eq!(m.timer_pending(), winner != Cause::Timer);
            assert_eq!(m.device_pending(), winner != Cause::Device);
            m.post_timer();
            m.post_device();
            for _ in 0..2 {
                assert_eq!(m.deliver_pending(), Ok(None));
                assert!(m.timer_pending() && m.device_pending());
                m.step().unwrap();
            }
        }
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
        m.step().unwrap();
        m.step().unwrap();
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Device)));
        m.step().unwrap();
        m.step().unwrap();
        assert_eq!(m.deliver_pending(), Ok(None));
    }

    #[test]
    fn preserve_mask_and_expiry_during_syscall() {
        for masked in [true, false] {
            let mut m = fixture(&[ST, ERET], masked);
            m.irq.remaining = Some(2);
            m.step().unwrap();
            assert!(!m.timer_pending());
            m.step().unwrap();
            assert!(m.timer_pending());
            assert_eq!(m.deliver_pending(), Ok(None));
            m.step().unwrap();
            assert_eq!(m.deliver_pending(), Ok((!masked).then_some(Cause::Timer)));
            assert_eq!(m.timer_pending(), masked);
            if !masked {
                assert_eq!(m.saved().unwrap().0.return_pc, 4);
            }
        }
    }

    #[test]
    fn failed_delivery_does_not_acknowledge() {
        let mut m = fixture(&[ST, ERET], false);
        m.post_timer();
        m.post_device();
        m.kernel.bank.stack.revoke();
        assert_eq!(m.deliver_pending(), Err(Failure::Invalid));
        assert_eq!(m.phase(), Phase::Quarantine(Failure::Invalid));
        assert!(m.timer_pending() && m.device_pending() && !m.irq.device_turn);
        assert_eq!(m.deliver_pending(), Ok(None));
    }

    #[test]
    fn timer_cannot_read_syscall_argument() {
        let mut m = fixture(&[ST, 0x58409020, 0x80840008, ERET], false);
        m.post_timer();
        m.deliver_pending().unwrap();
        m.step().unwrap();
        m.step().unwrap();
        assert_eq!(m.step(), Err(Failure::Authority));
        assert_eq!(m.saved().unwrap().1.registers[0], 80);
    }

    #[test]
    fn failed_switch_keeps_both_contexts_and_new_arrivals() {
        for late in [false, true] {
            let mut m = fixture(&[ST, 0x58409030, 0x58000001, 0x84040000, ERET], false);
            let mut cpu = Cpu::new(4, 1);
            cpu.registers[SP] = if late { 0x1800 } else { 0x2000 };
            m.irq.other = Some(Suspended {
                context: Machine::allocate_context().unwrap(),
                cpu: cpu.clone(),
                enabled: true,
            });
            let id = m.context_id();
            m.post_timer();
            m.deliver_pending().unwrap();
            for _ in 0..4 {
                m.step().unwrap();
            }
            assert!(m.irq.switch);
            assert_eq!(m.context_id(), id);
            m.post_timer();
            m.post_device();
            if late {
                m.injection = Some(Failure::Publication);
            }
            let reason = if late {
                Failure::Publication
            } else {
                Failure::Destination
            };
            assert_eq!(m.step(), Err(reason));
            assert_eq!(m.phase(), Phase::Quarantine(reason));
            assert_eq!(m.context_id(), id);
            assert_eq!(m.irq.other.as_ref().unwrap().cpu, cpu);
            assert_eq!(m.saved().unwrap().0.context, id);
            assert!(m.timer_pending() && m.device_pending());
        }
    }
}
